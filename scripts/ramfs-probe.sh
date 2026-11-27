#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/ramfs-probe.XXXXXXXX)
chmod 755 "$directory"
for arch in riscv64 loongarch64; do
    bash scripts/build.sh "$arch" release ramfs-probe
    env DISK= INITRD= timeout --foreground --kill-after=2s 20s \
        bash scripts/run.sh "$arch" >"$directory/$arch.log" 2>&1
    grep -Fq 'Gensokyo: imported RAM filesystem probe passed: rounds=32 lifecycle/bytes/heap' "$directory/$arch.log"
    grep -Fq 'Gensokyo: bounded RAM filesystem probe passed: quota/open-unlink/overflow/real-heap-OOM' "$directory/$arch.log"
    grep -Fq 'Gensokyo: frame-backed RAMFS probe passed: 3 MiB/quota/shared-lease/frame-reclamation' "$directory/$arch.log"
    grep -Fq 'Gensokyo: VFS mount probe passed: lower/RAM ownership, dotdot and open-unlink' "$directory/$arch.log"
    grep -Fq "Gensokyo: boot ok (arch=$arch)" "$directory/$arch.log"
    grep -Fq 'Gensokyo: shutdown' "$directory/$arch.log"
    ! grep -Eq 'Gensokyo: (PANIC:|TRAP )' "$directory/$arch.log"
done
echo "RAMFS COMPONENT PROBE OK: trusted mutations, quota, and frame/heap reclamation on both architectures ($directory)"
