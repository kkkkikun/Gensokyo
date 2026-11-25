#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/elf-chain.XXXXXXXX)
chmod 755 "$directory"
riscv64-linux-gnu-as -march=rv64imac -mabi=lp64 --defsym MAIN=1 tests/user/elf-chain.S -o "$directory/main.o"
riscv64-linux-gnu-as -march=rv64imac -mabi=lp64 tests/user/elf-chain.S -o "$directory/interpreter.o"
riscv64-linux-gnu-ld -pie --no-relax --build-id=none --dynamic-linker=/lib/chain-ld.so "$directory/main.o" -o "$directory/main.elf"
riscv64-linux-gnu-ld -pie --no-relax --build-id=none --dynamic-linker=/lib/missing-ld.so "$directory/main.o" -o "$directory/missing.elf"
riscv64-linux-gnu-ld -pie --no-relax --build-id=none --dynamic-linker=/lib/truncated-ld.so "$directory/main.o" -o "$directory/truncated.elf"
riscv64-linux-gnu-ld -pie --no-relax --build-id=none --no-dynamic-linker "$directory/interpreter.o" -o "$directory/interpreter.elf"
python3 - "$directory" <<'PY'
from pathlib import Path
import struct
import sys

directory = Path(sys.argv[1])
interpreter = directory / 'interpreter.elf'
data = interpreter.read_bytes()
phoff, = struct.unpack_from('<Q', data, 32)
phentsize, phnum = struct.unpack_from('<HH', data, 54)
table_end = phoff + phentsize * phnum
assert table_end < len(data) < 2 * 1024 * 1024
truncated = directory / 'truncated-ld.elf'
truncated.write_bytes(data[:table_end])
truncated.chmod(0o755)
# The original payload is unchanged. Add an unmapped tail beyond the former cap.
with interpreter.open('r+b') as stream:
    stream.truncate(2 * 1024 * 1024)
PY
for program in main missing interpreter; do
    riscv64-linux-gnu-readelf -h -l -d -r "$directory/$program.elf" >"$directory/$program.headers.log"
    riscv64-linux-gnu-objdump -d "$directory/$program.elf" >"$directory/$program.disassembly.log"
done
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
{
    echo 'mkdir /musl'; echo 'mkdir /musl/basic'; echo 'mkdir /glibc'; echo 'mkdir /glibc/lib'
    echo "write $directory/missing.elf /musl/basic/missing_interp"
    echo "write $directory/main.elf /musl/basic/chain_main"
    echo "write $directory/truncated.elf /musl/basic/truncated_interp"
    echo "write $directory/interpreter.elf /glibc/lib/chain-ld.so"
    echo "write $directory/truncated-ld.elf /glibc/lib/truncated-ld.so"
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv "$image" "$directory/"*.elf >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-elf-chain.py "$directory/serial.log"
echo "ELF INTERPRETER CHAIN OK ($directory)"
