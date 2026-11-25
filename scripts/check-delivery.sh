#!/usr/bin/env bash
# Build an isolated source-only delivery tree after removing every hidden
# path component. Never clean or rewrite the developer's original worktree.
set -euo pipefail
cd "$(dirname "$0")/.."
origin=$PWD
mode=${1:-build}
[[ "$mode" == build || "$mode" == platform || "$mode" == ramfs ]] || { echo 'Unknown delivery mode' >&2; exit 2; }
mkdir -p logs
evidence=$(mktemp -d logs/delivery.XXXXXXXX)
chmod 755 "$evidence"
python3 - "$evidence" <<'PY'
from pathlib import Path
import hashlib
import json
import shutil
import sys
root = Path.cwd()
destination = root / sys.argv[1] / 'source'
destination.mkdir()
inputs = ['Makefile', 'Cargo.toml', 'Cargo.lock', 'README.md', 'AGENTS.md', 'config/cargo.toml',
          'config/boot-plan.conf', 'config/boot-plan-la.conf', 'config/vendor-hidden',
          'kernel', 'scripts', 'vendor', 'docs', 'tests']
for source in inputs:
    start = root / source
    paths = start.rglob('*') if start.is_dir() else [start]
    for path in paths:
        relative = path.relative_to(root)
        if any(part.startswith('.') or part == '__pycache__' for part in relative.parts):
            continue
        if path.is_symlink():
            raise RuntimeError('delivery source must not depend on symlinks: ' + str(relative))
        if not path.is_file() or path.suffix == '.pyc':
            continue
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(path, target)
assert not any(any(part.startswith('.') for part in p.relative_to(destination).parts)
               for p in destination.rglob('*'))
assert not (destination / 'config/remote.env').exists()
assert not (destination / 'tests-artifacts').exists()
records = {str(p.relative_to(destination)): hashlib.sha256(p.read_bytes()).hexdigest()
           for p in sorted(destination.rglob('*')) if p.is_file()}
(destination.parent / 'source-manifest.json').write_text(json.dumps(records, indent=2) + '\n')
print('Filtered delivery source files:', len(records))
PY
cd "$evidence/source"
# No target cache from earlier builds can mask missing filtered inputs.
# /tmp is private to this disposable container and is not downloaded as logs.
export CARGO_TARGET_DIR
CARGO_TARGET_DIR=$(mktemp -d /tmp/gensokyo-delivery-target.XXXXXXXX)
if [[ "$mode" == ramfs ]]; then
    python3 scripts/prepare-vendor.py
    cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features ramfs-probe
    bash scripts/ramfs-probe.sh
    echo 'RAMFS FILTERED DELIVERY OK: fresh offline build and dual trusted component execution'
    exit 0
fi
make all FEATURES=disk-suite
sha256sum kernel-rv kernel-la >../suite-kernels.sha256
make all
sha256sum kernel-rv kernel-la >../default-kernels.sha256
for elf in kernel-rv kernel-la; do
    file "$elf"
    # Require actual ELF bytes, not a command's success or an empty file.
    python3 - "$elf" <<'PY'
from pathlib import Path
import sys
image = Path(sys.argv[1]).read_bytes()
assert image[:7] == b'\x7fELF\x02\x01\x01'
expected = 243 if sys.argv[1] == 'kernel-rv' else 258
assert int.from_bytes(image[18:20], 'little') == expected
assert int.from_bytes(image[16:18], 'little') == 2
PY
done
echo 'DELIVERY BUILD OK: filtered hidden files, fresh target cache, optional suite and default dual ELF'
if [[ "$mode" == platform ]]; then
    # Keep the original public input and new 4GiB raw image outside logs,
    # while running only scripts/kernel sources in the filtered source tree.
    # The fixed asset digest is still verified by platform-probe.sh.
    GENSOKYO_PLATFORM_ASSET="$origin/official-rv.img.xz" \
    GENSOKYO_PLATFORM_RUNTIME_ROOT="$origin/tests-artifacts" \
        bash scripts/platform-probe.sh
    for arch in riscv64 loongarch64; do
        # Use these very same filtered-tree default artifacts. Their debug
        # paths differ from normal builds, so an older boot is not substituted.
        env QEMU_CONTEST_DEVICES=1 DISK= INITRD= \
            timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" \
            >"../no-disk-$arch.log" 2>&1
        grep -Fq "Gensokyo: boot ok (arch=$arch)" "../no-disk-$arch.log"
        grep -Fq 'Gensokyo: shutdown' "../no-disk-$arch.log"
        ! grep -Eq 'Gensokyo: (PANIC:|TRAP )' "../no-disk-$arch.log"
    done
    echo 'DELIVERY PLATFORM EXECUTION COMPLETE: independent filtered build, original official image'
fi
