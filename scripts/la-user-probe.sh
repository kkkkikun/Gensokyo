#!/usr/bin/env bash
# Focused validation for LoongArch64 Mainline Stage 1:
#   - release & debug loongarch64 user-probe (3 rounds x 12 scenarios + 2 checks)
#   - loongarch64 trap-nested release probe (non-overlapping kernel trap frames)
#   - loongarch64 user-elf initrd probe (LP64S static ELF positive + RV64 negative)
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

echo "== loongarch64 user-probe (release and debug) =="
for profile in release debug; do
    bash scripts/build.sh loongarch64 "$profile" user-probe
    log="logs/la64-user-probe-$profile.log"
    status=0
    timeout --foreground --kill-after=2s 60s bash scripts/run.sh loongarch64 >"$log" 2>&1 || status=$?
    echo "la64 user-probe ($profile) status=$status log=$log"
    if [[ "$status" != 0 ]]; then
        tail -40 "$log" || true
        exit "$status"
    fi
    python3 scripts/check-user.py "$log" loongarch64
done

echo "== loongarch64 nested supervisor trap run =="
bash scripts/build.sh loongarch64 release trap-nested
log="logs/la64-probe-trap-nested.log"
status=0
timeout --foreground --kill-after=2s 30s bash scripts/run.sh loongarch64 >"$log" 2>&1 || status=$?
echo "la64 nested trap run status=$status log=$log"
if [[ "$status" != 0 && "$status" != 1 ]]; then
    tail -40 "$log" || true
    exit "$status"
fi
python3 scripts/check-nested-trap.py "$log" loongarch64

echo "== loongarch64 user-elf initrd positive and wrong-arch negative runs =="
directory=$(mktemp -d logs/la64-user-elf.XXXXXXXX)
chmod 755 "$directory"
la_elf="$directory/la64_initrd.elf"
rv_elf="$directory/rv64_wrong_arch.elf"

loongarch64-linux-gnu-gcc -O2 -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -mabi=lp64s -msoft-float \
    -Wl,--build-id=none,-z,max-page-size=4096,-z,common-page-size=4096 \
    -T tests/user/user-la64.ld tests/user/la64_initrd.c -o "$la_elf"
riscv64-linux-gnu-gcc -O2 -ffreestanding -fno-builtin -fno-stack-protector \
    -nostdlib -nostartfiles -static -no-pie -march=rv64imac -mabi=lp64 -mno-relax \
    -msmall-data-limit=0 -Wl,--no-relax,--build-id=none -T tests/user/user.ld \
    tests/user/readv.c -o "$rv_elf"
sha256sum "$la_elf" "$rv_elf" >"$directory/inputs.sha256"

bash scripts/build.sh loongarch64 release user-elf

log_pos="$directory/positive.log"
status=0
MEMORY=4G INITRD="$la_elf" timeout --foreground --kill-after=2s 45s \
    bash scripts/run.sh loongarch64 >"$log_pos" 2>&1 || status=$?
echo "la64 user-elf positive status=$status log=$log_pos"
if [[ "$status" != 0 ]]; then
    tail -40 "$log_pos" || true
    exit "$status"
fi
python3 scripts/check-la-elf.py positive "$log_pos"

log_neg="$directory/negative.log"
status=0
MEMORY=4G INITRD="$rv_elf" timeout --foreground --kill-after=2s 30s \
    bash scripts/run.sh loongarch64 >"$log_neg" 2>&1 || status=$?
echo "la64 user-elf negative status=$status log=$log_neg"
if [[ "$status" != 0 ]]; then
    tail -40 "$log_neg" || true
    exit "$status"
fi
python3 scripts/check-la-elf.py negative "$log_neg"

echo "LA64 USER PROBE & INITRD ELF OK ($directory)"
