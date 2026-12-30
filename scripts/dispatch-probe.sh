#!/usr/bin/env bash
# Run after make all FEATURES=contest or FEATURES=contest,serial-dispatch.
# The extra vCPUs exercise firmware boot configurations, not SMP scheduling.
set -euo pipefail
cd "$(dirname "$0")/.."
test -s kernel-rv && test -s kernel-la || { echo "Build both kernels first" >&2; exit 2; }
mkdir -p logs
work=$(mktemp -d "$PWD/logs/dispatch.XXXXXXXX")
chmod 755 "$work"
sha256sum kernel-rv kernel-la >"$work/kernels.sha256"
for cpus in 1 2 4; do
    echo "pthread ABI, $cpus vCPU(s)"
    PTHREAD_PREBUILT=1 PTHREAD_CPUS=$cpus bash scripts/pthread-probe.sh
done
bash scripts/ramfs-path-probe.sh
bash scripts/pipe-bulk-probe.sh
sha256sum --check "$work/kernels.sha256"
echo "DISPATCH PASS ($work)"
