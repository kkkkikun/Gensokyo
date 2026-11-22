#!/usr/bin/env bash
# Focused verification for the restricted user-mode stage.
#
# It checks that the default build, the user-probe build and the trap entry
# still work, without running the full 48-scenario smoke suite. The user probe
# run is reported but does not fail this script: the full probe and lifecycle
# acceptance belongs to the next stage.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

echo "== check: format, host tests, default clippy =="
make check

echo "== default builds: both architectures =="
make all

echo "== user-probe builds: riscv64 release and debug =="
bash scripts/build.sh riscv64 release user-probe
cp kernel-rv kernel-rv-user-probe
bash scripts/build.sh riscv64 debug user-probe
cp kernel-rv kernel-rv-user-probe-debug
make all

echo "== normal boots =="
for arch in riscv64 loongarch64; do
    log="logs/focused-$arch-boot.log"
    status=0
    timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
    grep -Fq "Gensokyo: boot ok (arch=$arch)" "$log"
    grep -Fq "Gensokyo: shutdown" "$log"
    if grep -Fq "Gensokyo: PANIC:" "$log"; then cat "$log"; exit 1; fi
    echo "PASS: $arch normal boot (log=$log)"
done

echo "== representative fatal trap case =="
bash scripts/build.sh riscv64 release trap-illegal
log="logs/focused-riscv64-trap-illegal.log"
status=0
timeout --foreground --kill-after=2s 15s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
if [[ "$status" != 0 && "$status" != 1 ]]; then cat "$log"; exit 1; fi
python3 scripts/check-trap.py riscv64 illegal "$log" kernel-rv
make all

echo "== reported user probe run (not part of this gate) =="
bash scripts/build.sh riscv64 release user-probe
log="logs/focused-riscv64-user-probe.log"
status=0
timeout --foreground --kill-after=2s 60s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "user-probe run status=$status log=$log"
if [[ "$status" == 0 ]]; then
    python3 scripts/check-user.py "$log" || echo "user-probe checker reported a problem"
else
    tail -20 "$log" || true
fi
make all
echo "FOCUSED OK"
