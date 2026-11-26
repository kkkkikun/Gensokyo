#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/la-high-user.XXXXXXXX)
chmod 755 "$directory"
sed 's/\. = 0x4000;/\. = 0x120000000;/' tests/user/user-la64.ld >"$directory/high.ld"
loongarch64-linux-gnu-gcc -O2 -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -mabi=lp64s -msoft-float \
    -Wl,--build-id=none,-z,max-page-size=4096,-z,common-page-size=4096 \
    -T "$directory/high.ld" tests/user/la64-high-user.c -o "$directory/probe.elf"
python3 -B - "$directory" <<'PY'
from pathlib import Path
import struct
import sys

directory = Path(sys.argv[1])
image = bytearray((directory / "probe.elf").read_bytes())
phoff, = struct.unpack_from("<Q", image, 32)
phentsize, phnum = struct.unpack_from("<HH", image, 54)
loads = [
    loc for index in range(phnum)
    if struct.unpack_from("<I", image, loc := phoff + index * phentsize)[0] == 1
]
assert len(loads) == 1
load = loads[0]
vaddr, = struct.unpack_from("<Q", image, load + 16)
filesz, old_memsz = struct.unpack_from("<QQ", image, load + 32)
assert vaddr % 4096 == 0 and filesz <= old_memsz < 2032 * 4096
# Original synthetic probe, unchanged instructions. Grow only its zero-fill
# tail. The 16-page stack makes these totals 2048 and 2049 respectively.
for name, pages in (("probe.elf", 2032), ("over-budget.elf", 2033)):
    struct.pack_into("<Q", image, load + 40, pages * 4096)
    path = directory / name
    path.write_bytes(image)
    path.chmod(0o755)
PY
loongarch64-linux-gnu-readelf -h -l -W "$directory/probe.elf" >"$directory/elf.log"
bash scripts/build.sh loongarch64 release contest
image="$PWD/$directory/disk.img"
truncate -s 16M "$image"
mke2fs -t ext4 -b 4096 -F "$image" >"$directory/mkfs.log" 2>&1
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/high_user\nwrite %s /musl/basic/over_startup_budget\n' \
    "$directory/probe.elf" "$directory/over-budget.elf" >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-la "$directory/probe.elf" "$directory/over-budget.elf" "$image" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
for memory in 1G 4G; do
    env DISK="$image" INITRD= QEMU_SMP=1 MEMORY="$memory" QEMU_DISK_READONLY=1 \
        timeout --foreground --kill-after=2s 30s bash scripts/run.sh loongarch64 >"$directory/serial-$memory.log" 2>&1
done
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 -B - "$directory" <<'PY'
from pathlib import Path
import re
import sys

directory = Path(sys.argv[1])
text = (directory / "serial-1G.log").read_text()
assert "LA HIGH FAIL" not in text and "Gensokyo: PANIC:" not in text
assert "main-entry=0x120" in text
assert "startup pages main=2032 interpreter=0 stack=16 total=2048 limit=2048" in text
assert text.count("LA HIGH ELF AND CLONE TID OK\n") == 1
assert "process family children=1 reaped=2" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "fork failures signal=0 files=0 data-frames=0 table-frames=0 vm-metadata=0 table-metadata=0 capacity=0 tid-fault=1" in text
assert "live processes after the run: 0" in text
terminal = re.search(r"the program ended with Exited\(0\), free frames before=(\d+) after=(\d+)", text)
assert terminal and terminal[1] == terminal[2]
frames = re.search(r"fork frames max-child-charge=(\d+) min-free-after-publication=(\d+)", text)
assert frames and int(frames[1]) >= 2048 and int(frames[2]) > 0
assert "disk suite result: /musl/basic/high_user: exited=0" in text
collision = (directory / "serial-4G.log").read_text()
assert "RAM 0x80000000..0x170000000" in collision
assert "LA HIGH ELF AND CLONE TID OK" not in collision
assert "disk suite result: /musl/basic/high_user: rejected=segment not mapped" in collision
for log in (text, collision):
    assert "balanced=true" in log and "Gensokyo: PANIC:" not in log
    assert "boot ok (arch=loongarch64)" in log and "Gensokyo: shutdown" in log
    assert "startup budget refused: main=2033 interpreter=0 stack=16 total=2049 limit=2048" in log
    assert "disk suite result: /musl/basic/over_startup_budget: rejected=too many pages" in log
    accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", log, re.M)
    assert len(accounts) == 2 and all(a == b and live == "0" for a, b, live, _, _ in accounts)
print("PASS: LA 2048-page ELF and fork, 2049-page rejection, split window and reclamation")
PY
echo "LA HIGH USER PROBE OK ($directory)"
