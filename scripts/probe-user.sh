#!/usr/bin/env bash
# Focused entry for the restricted user-mode stage.
#
# It builds the user-probe kernel, runs it under QEMU and validates the log
# with the checker. The exit status of the run and the checker result are both
# propagated, so the caller cannot mistake a reported run for a passed one.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

echo "== user-probe build and run =="
bash scripts/build.sh riscv64 release user-probe
log="logs/probe-user.log"
status=0
timeout --foreground --kill-after=2s 60s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "probe run status=$status log=$log"
if [[ "$status" != 0 ]]; then
    tail -40 "$log" || true
    exit "$status"
fi
python3 scripts/check-user.py "$log"

echo "== nested supervisor trap run =="
bash scripts/build.sh riscv64 release trap-nested
log="logs/probe-trap-nested.log"
status=0
timeout --foreground --kill-after=2s 60s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
echo "nested trap run status=$status log=$log"
# The nested trap is fatal by design, so the run ends with a failure status.
if [[ "$status" != 0 && "$status" != 1 ]]; then
    tail -40 "$log" || true
    exit "$status"
fi
python3 scripts/check-nested-trap.py "$log"
echo "PROBE OK"
