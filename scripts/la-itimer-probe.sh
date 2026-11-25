#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/la-itimer.XXXXXXXX)
chmod 755 "$directory"
programs=(control spin sleep blocked caught)
for mode in "${!programs[@]}"; do
    name=${programs[$mode]}
    loongarch64-linux-gnu-gcc -O2 -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie -mabi=lp64s -msoft-float -DMODE="$mode" \
        -Wl,--build-id=none,-z,max-page-size=4096,-z,common-page-size=4096 \
        -T tests/user/user-la64.ld tests/user/la64-itimer.c -o "$directory/$name.elf"
done
bash scripts/build.sh loongarch64 release contest
image="$PWD/$directory/disk.img"
truncate -s 16M "$image"
mke2fs -t ext4 -b 4096 -F "$image" >"$directory/mkfs.log" 2>&1
{
    printf 'mkdir /musl\nmkdir /musl/basic\n'
    for name in "${programs[@]}"; do
        printf 'write %s/%s.elf /musl/basic/timer_%s\n' "$directory" "$name" "$name"
    done
} >"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-la "$directory/"*.elf "$image" >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= QEMU_SMP=1 MEMORY=1G QEMU_DISK_READONLY=1 \
    timeout --foreground --kill-after=2s 30s bash scripts/run.sh loongarch64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 -B - "$directory/serial.log" <<'PY'
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text()
assert "ITIMER FAIL" not in text and "Gensokyo: PANIC:" not in text
assert namespace_heap_verified(text)
assert "boot ok (arch=loongarch64)" in text and "Gensokyo: shutdown" in text
expected = {
    "control": ("ITIMER CONTROL OK", "exited=0"),
    "spin": ("ITIMER SPIN ARMED", "Signaled(14)"),
    "sleep": ("ITIMER SLEEP ARMED", "Signaled(14)"),
    "blocked": ("ITIMER BLOCKED PENDING", "Signaled(14)"),
    "caught": ("ITIMER CAUGHT PENDING", "Signaled(14)"),
}
for name, (marker, terminal) in expected.items():
    path = f"/musl/basic/timer_{name}"
    payload = text.split(f"disk suite begin: {path}\n", 1)[1]
    payload = payload.split("Gensokyo: disk suite begin: ", 1)[0]
    assert marker in payload and f"disk suite result: {path}: {terminal}\n" in payload
    assert "unsupported syscalls count=0 first=0 last=0" in payload
    accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", payload, re.M)
    assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
assert text.count("watchdog disarmed: ecfg-after=0") == 5
assert "watchdog interrupt: code=0/ti" not in text
print("PASS: real timer arm/disarm, copyout, fork lifetime, real interrupt, pending/default SIGALRM")
PY
echo "LA ITIMER PROBE OK ($directory)"
