#!/usr/bin/env bash
# One readonly filesystem, one QEMU boot, multiple actual user programs.
# Includes malformed ELF content between working programs, a plain file,
# an empty file and nested directories. No group/scoring claim is inferred
# from the kernel's exit counts; each upstream checker runs independently.
set -euo pipefail
cd "$(dirname "$0")/.."
programs=(write getpid uname brk gettimeofday sleep)
artifact=tests-artifacts/official-basic
mkdir -p logs
directory=$(mktemp -d logs/disk-suite.XXXXXXXX)
# Docker creates files as root; the SSH user must be able to fetch evidence.
# Only this new evidence directory is made traversable/readable.
chmod 755 "$directory"
image="$PWD/$directory/suite.img"
VARIANTS=adapted bash scripts/official-basic.sh "${programs[@]}" >"$directory/program-build.log" 2>&1
bash scripts/build.sh riscv64 release disk-suite
dd if=/dev/zero of="$image" bs=4096 count=8192 status=none
mke2fs -t ext4 -b 4096 -F "$image" 8192 >"$directory/mkfs.log" 2>&1
printf '\177ELFmalformed\n' >"$directory/rejected.elf"
# An explicit probe, not an official result: replace the first instruction
# of a copy of write with the RV reserved compressed instruction 0x0000.
python3 - "$artifact/out/write-adapted.elf" "$directory/fault.elf" <<'PY'
from pathlib import Path
import struct
import sys
image = bytearray(Path(sys.argv[1]).read_bytes())
entry, phoff = struct.unpack_from('<QQ', image, 24)
phentsize, phnum = struct.unpack_from('<HH', image, 54)
for index in range(phnum):
    kind, flags, offset, vaddr, _, filesz, _, _ = struct.unpack_from('<IIQQQQQQ', image, phoff + index * phentsize)
    if kind == 1 and flags & 1 and vaddr <= entry and entry + 2 <= vaddr + filesz:
        start = offset + entry - vaddr
        image[start:start + 2] = b'\x00\x00'
        break
else:
    raise RuntimeError('entry is not inside an executable file-backed segment')
Path(sys.argv[2]).write_bytes(image)
# Both are explicit controlled probes, not official test results. One never
# executes ecall; the other requests 60 seconds in the polling nanosleep.
spinning = bytearray(Path(sys.argv[1]).read_bytes())
spinning[start:start + 4] = struct.pack('<I', 0x0000006f)  # jal zero, 0
Path(sys.argv[2]).with_name('spinning.elf').write_bytes(spinning)
zero_sp = bytearray(Path(sys.argv[1]).read_bytes())
zero_sp[start:start + 8] = struct.pack('<II', 0x00000113, 0x0000006f)  # li sp,0; j .
Path(sys.argv[2]).with_name('zero-sp.elf').write_bytes(zero_sp)
sleeping = bytearray(Path(sys.argv[1]).read_bytes())
instructions = [0xff010113, 0x03c00293, 0x00513023, 0x00013423,
                0x00010513, 0x00000593, 0x06500893, 0x00000073, 0x0000006f]
# addi sp,-16; li t0,60; sd t0,0(sp); sd zero,8(sp); mv a0,sp;
# li a1,0; li a7,101; ecall; j . (would loop if incorrectly resumed).
sleeping[start:start + 4 * len(instructions)] = struct.pack('<' + 'I' * len(instructions), *instructions)
Path(sys.argv[2]).with_name('long-sleep.elf').write_bytes(sleeping)
PY
riscv64-linux-gnu-objdump -d "$directory/spinning.elf" >"$directory/spinning.disassembly"
riscv64-linux-gnu-objdump -d "$directory/zero-sp.elf" >"$directory/zero-sp.disassembly"
riscv64-linux-gnu-objdump -d "$directory/long-sleep.elf" >"$directory/long-sleep.disassembly"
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
    echo "write $directory/plain.txt /musl/basic/plain.txt"
    echo "write $directory/empty /musl/basic/empty"
    for program in "${programs[@]}"; do
        echo "write $artifact/out/$program-adapted.elf /musl/basic/$program"
    done
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
before=$(sha256sum "$image" | cut -d' ' -f1)
sha256sum kernel-rv "$image" "$artifact"/out/*-adapted.elf >"$directory/inputs.sha256"
sha256sum "$directory/"*.elf >>"$directory/inputs.sha256"
log="$directory/serial.log"
status=0
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 45s \
    bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "Disk suite boot status=$status log=$log"
[[ "$status" == 0 ]] || { tail -35 "$log"; exit 1; }
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-disk-suite.py "$log" "$artifact/basic/user/src/oscomp" "${programs[@]}"

# Same feature must handle absent/invalid media without entering user mode.
for mode in no-disk bad-filesystem; do
    bad_log="$directory/$mode.log"
    if [[ "$mode" == no-disk ]]; then disk=; else
        disk="$PWD/$directory/bad.img"
        dd if=/dev/zero of="$disk" bs=4096 count=32 status=none
    fi
    env DISK="$disk" INITRD= timeout --foreground --kill-after=2s 15s \
        bash scripts/run.sh riscv64 >"$bad_log" 2>&1
    grep -Fq 'Gensokyo: disk suite unavailable:' "$bad_log"
    grep -Fq 'Gensokyo: boot ok' "$bad_log"
    grep -Fq 'Gensokyo: shutdown' "$bad_log"
    if grep -Eq 'Gensokyo: (PANIC:|TRAP |disk suite begin:)' "$bad_log"; then exit 1; fi
done
echo "DISK SUITE OK: six actual checkers, rejected/faulted continuation, accounting, missing/invalid disk ($directory)"
