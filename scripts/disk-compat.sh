#!/usr/bin/env bash
# Focused compatibility of the original /init entry after factoring out
# run_path. The caller has built the official write artifact in this batch.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/disk-compat.XXXXXXXX)
chmod 755 "$directory"
image="$PWD/$directory/single.img"
elf=tests-artifacts/official-basic/out/write-adapted.elf
[[ -f "$elf" ]]
cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked \
    --target riscv64imac-unknown-none-elf --features disk-elf -- -D warnings
bash scripts/build.sh riscv64 release disk-elf
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
debugfs -w -R "write $elf /init" "$image" >"$directory/debugfs.log" 2>&1
before=$(sha256sum "$image" | cut -d' ' -f1)
log="$directory/serial.log"
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh riscv64 >"$log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 - "$log" <<'PY'
from pathlib import Path
import re
import sys
text = Path(sys.argv[1]).read_text()
assert '-initrd' not in text
assert 'Gensokyo: disk elf program result: Exited(0)' in text
assert 'Gensokyo: user elf: live processes after the run: 0' in text
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
assert 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
frames = re.findall(r'free frames before=(\d+) after=(\d+)', text)
assert len(frames) == 1 and frames[0][0] == frames[0][1]
PY
python3 scripts/official-check.py "$log" tests-artifacts/official-basic/basic/user/src/oscomp write
sha256sum kernel-rv "$image" "$elf" >"$directory/inputs.sha256"
echo "DISK COMPAT OK ($directory)"
