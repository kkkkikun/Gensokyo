#!/usr/bin/env bash
# Submission entry check: make all, then one supplied test disk, no initrd
# or special guest kernel flags. This fixture checks layout/protocol only;
# both directory labels contain the same explicitly adapted upstream ELFs.
set -euo pipefail
cd "$(dirname "$0")/.."
programs=(write getpid uname brk gettimeofday sleep)
artifact=tests-artifacts/official-basic
mkdir -p logs
directory=$(mktemp -d logs/contest-boot.XXXXXXXX)
chmod 755 "$directory"
VARIANTS=adapted bash scripts/official-basic.sh "${programs[@]}" >"$directory/program-build.log" 2>&1
make all
image="$PWD/$directory/test-disk.img"
dd if=/dev/zero of="$image" bs=4096 count=8192 status=none
mke2fs -t ext4 -b 4096 -F "$image" 8192 >"$directory/mkfs.log" 2>&1
printf '\177ELFbad\n' >"$directory/rejected.elf"
printf 'not a program\n' >"$directory/plain.txt"
python3 - "$artifact/out/write-adapted.elf" "$directory/ignored-spin.elf" <<'PY'
from pathlib import Path
import struct
import sys
image = bytearray(Path(sys.argv[1]).read_bytes())
entry, phoff = struct.unpack_from('<QQ', image, 24)
size, count = struct.unpack_from('<HH', image, 54)
for i in range(count):
    kind, flags, offset, vaddr, _, filesz, _, _ = struct.unpack_from('<IIQQQQQQ', image, phoff + size*i)
    if kind == 1 and flags & 1 and vaddr <= entry and entry + 4 <= vaddr + filesz:
        start = offset + entry - vaddr
        image[start:start+4] = struct.pack('<I', 0x0000006f)
        break
else:
    raise RuntimeError('no executable entry')
Path(sys.argv[2]).write_bytes(image)
PY
{
    echo "write $directory/ignored-spin.elf /ignored-spin"
    for flavor in musl glibc; do
        echo "mkdir /$flavor"
        echo "mkdir /$flavor/basic"
        echo "write $directory/plain.txt /$flavor/basic/run-all.sh"
        if [[ "$flavor" == musl ]]; then echo "write $directory/rejected.elf /$flavor/basic/rejected"; fi
        for program in "${programs[@]}"; do
            echo "write $artifact/out/$program-adapted.elf /$flavor/basic/$program"
        done
    done
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv kernel-la "$image" "$artifact"/out/*-adapted.elf >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 45s \
    bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-contest-boot.py "$directory/serial.log" "$artifact/basic/user/src/oscomp" "${programs[@]}"

# A new copy is offered writable as on the contest command, while the kernel
# remains a read-only client. Also include the unrelated network device and
# UTC RTC: discovering a block must not depend on every other slot being empty.
mkdir "$directory/platform"
platform_image="$PWD/$directory/platform/test-disk.img"
cp -- "$image" "$platform_image"
platform_before=$(sha256sum "$platform_image" | cut -d' ' -f1)
env QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=0 DISK="$platform_image" INITRD= \
    timeout --foreground --kill-after=2s 45s bash scripts/run.sh riscv64 >"$directory/platform/serial.log" 2>&1
[[ "$(sha256sum "$platform_image" | cut -d' ' -f1)" == "$platform_before" ]]
python3 scripts/check-contest-boot.py "$directory/platform/serial.log" "$artifact/basic/user/src/oscomp" "${programs[@]}"

# Missing selected directories do not produce empty, apparently run groups.
empty="$PWD/$directory/empty.img"
dd if=/dev/zero of="$empty" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$empty" 4096 >"$directory/empty-mkfs.log" 2>&1
env DISK="$empty" INITRD= timeout --foreground --kill-after=2s 15s \
    bash scripts/run.sh riscv64 >"$directory/empty.log" 2>&1
grep -Fq 'Gensokyo: boot plan finished: groups-run=0' "$directory/empty.log"
grep -Fq 'Gensokyo: shutdown' "$directory/empty.log"
! grep -Fq '#### OS COMP TEST GROUP START' "$directory/empty.log"
! grep -Eq 'Gensokyo: (PANIC:|TRAP |disk suite begin:)' "$directory/empty.log"

# LoongArch64 same contest boot plan over PCIe virtio-blk (including fstat/statx),
# with extra contest platform devices and read-only guest safety against writable image.
la_programs=(write getpid uname brk gettimeofday sleep fstat)
mkdir "$directory/la"
bash scripts/la-basic-build.sh "$directory/la/bin" "${la_programs[@]}" >"$directory/la/program-build.log" 2>&1
loongarch64-linux-gnu-as -mabi=lp64d -o "$directory/la/spin.o" - <<<$'.text\n1: b 1b\n'
loongarch64-linux-gnu-objcopy -O binary -j .text "$directory/la/spin.o" "$directory/la/spin.bin"
python3 - "$directory/la/bin/write.elf" "$directory/la/ignored-spin.elf" "$directory/la/spin.bin" <<'PY'
from pathlib import Path
import struct
import sys
image = bytearray(Path(sys.argv[1]).read_bytes())
spin = Path(sys.argv[3]).read_bytes()
entry, phoff = struct.unpack_from('<QQ', image, 24)
size, count = struct.unpack_from('<HH', image, 54)
for i in range(count):
    kind, flags, offset, vaddr, _, filesz, _, _ = struct.unpack_from('<IIQQQQQQ', image, phoff + size * i)
    if kind == 1 and flags & 1 and vaddr <= entry and entry + len(spin) <= vaddr + filesz:
        start = offset + entry - vaddr
        image[start:start + len(spin)] = spin
        break
else:
    raise RuntimeError('no executable entry')
Path(sys.argv[2]).write_bytes(image)
PY
la_image="$PWD/$directory/la/test-disk.img"
dd if=/dev/zero of="$la_image" bs=4096 count=8192 status=none
mke2fs -t ext4 -b 4096 -F "$la_image" 8192 >"$directory/la/mkfs.log" 2>&1
{
    echo "write $directory/la/ignored-spin.elf /ignored-spin"
    for flavor in musl glibc; do
        echo "mkdir /$flavor"
        echo "mkdir /$flavor/basic"
        echo "write $directory/plain.txt /$flavor/basic/run-all.sh"
        echo "write $directory/la/bin/text.txt /$flavor/basic/text.txt"
        if [[ "$flavor" == musl ]]; then echo "write $directory/rejected.elf /$flavor/basic/rejected"; fi
        for program in "${la_programs[@]}"; do
            echo "write $directory/la/bin/$program.elf /$flavor/basic/$program"
        done
    done
} >"$directory/la/debugfs.commands"
debugfs -w -f "$directory/la/debugfs.commands" "$la_image" >"$directory/la/debugfs.log" 2>&1
sha256sum "$la_image" "$directory/la/bin/"*.elf >>"$directory/inputs.sha256"
la_before=$(sha256sum "$la_image" | cut -d' ' -f1)
env QEMU_CONTEST_DEVICES=1 QEMU_DISK_READONLY=0 DISK="$la_image" INITRD= \
    timeout --foreground --kill-after=2s 45s bash scripts/run.sh loongarch64 >"$directory/la/serial.log" 2>&1
[[ "$(sha256sum "$la_image" | cut -d' ' -f1)" == "$la_before" ]]
python3 scripts/check-contest-boot.py --arch loongarch64 "$directory/la/serial.log" "$artifact/basic/user/src/oscomp" "${la_programs[@]}"

env DISK="$empty" INITRD= timeout --foreground --kill-after=2s 15s \
    bash scripts/run.sh loongarch64 >"$directory/empty-la.log" 2>&1
grep -Fq 'Gensokyo: boot plan finished: groups-run=0' "$directory/empty-la.log"
grep -Fq 'Gensokyo: shutdown' "$directory/empty-la.log"
! grep -Fq '#### OS COMP TEST GROUP START' "$directory/empty-la.log"
! grep -Eq 'Gensokyo: (PANIC:|TRAP |disk suite begin:)' "$directory/empty-la.log"

for arch in riscv64 loongarch64; do
    env QEMU_CONTEST_DEVICES=1 DISK= INITRD= timeout --foreground --kill-after=2s 15s \
        bash scripts/run.sh "$arch" >"$directory/no-disk-$arch.log" 2>&1
    grep -Fq "Gensokyo: boot ok (arch=$arch)" "$directory/no-disk-$arch.log"
    grep -Fq 'Gensokyo: shutdown' "$directory/no-disk-$arch.log"
    ! grep -Eq 'Gensokyo: (PANIC:|TRAP )' "$directory/no-disk-$arch.log"
done
echo "CONTEST BOOT OK: default make all, configured groups, skipped unrelated ELF, empty/no disk, dual-arch contest disk ($directory)"
