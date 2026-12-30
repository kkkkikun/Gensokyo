#!/usr/bin/env bash
# Build the opt-in boot stress image, then exercise the normal trap vector
# after boot interrupts have been masked. This replaces kernel-rv/kernel-la.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
work=$(mktemp -d logs/smp-irq.XXXXXXXX)
chmod 755 "$work"
echo "$work"
make all FEATURES=smp-irq-probe
python3 -B scripts/smp-boot-probe.py --rounds 1 --stress
for arch in riscv64 loongarch64; do
    for mode in user-probe trap-nested; do
        bash scripts/build.sh "$arch" release "$mode,smp-boot"
        log="$work/$arch-$mode.log"
        status=0
        QEMU_SMP=4 timeout --foreground --kill-after=2s 60s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$mode" == user-probe ]]; then
            [[ "$status" == 0 ]]
            python3 -B scripts/check-user.py "$log" "$arch"
        else
            # The nested kernel fault terminates deliberately, after peer stop.
            [[ "$status" == 0 || "$status" == 1 ]]
            python3 -B scripts/check-nested-trap.py "$log" "$arch"
        fi
        [[ $(grep -c '^IRQ local cpu=' "$log") == 4 ]]
        [[ $(grep -c '^SMP stopped cpu=' "$log") == 3 ]]
    done
done
echo "SMP IRQ PASS"
