#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
for arch in riscv64 loongarch64; do
    for mode in boot panic bss-failure; do
        features=
        if [[ "$mode" == panic ]]; then features=boot-panic; fi
        if [[ "$mode" == bss-failure ]]; then features=boot-skip-bss-clear; fi
        bash scripts/build.sh "$arch" release "$features"
        log="logs/$arch-$mode.log"
        status=0
        timeout --foreground 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$status" != 0 && "$status" != 1 ]]; then
            cat "$log"; echo "FAIL: $arch/$mode exited with $status" >&2; exit 1
        fi
        if [[ "$mode" == bss-failure ]]; then
            grep -Fq 'Gensokyo: PANIC:' "$log"
            grep -Fq 'BSS clearing failed' "$log"
            if grep -Eq 'Gensokyo: boot ok|Gensokyo: BSS/data checks passed' "$log"; then
                cat "$log"; exit 1
            fi
            echo "PASS: $arch/$mode (missing BSS clearing detected, log=$log)"
            continue
        fi
        grep -Fq "Gensokyo: entered Rust (arch=$arch)" "$log"
        grep -Fq "Gensokyo: trap handler ready (arch=$arch)" "$log"
        grep -Fq 'Gensokyo: BSS/data checks passed' "$log"
        if [[ "$mode" == boot ]]; then
            [[ "$status" == 0 ]]
            grep -Fq "Gensokyo: boot ok (arch=$arch)" "$log"
            grep -Fq 'Gensokyo: shutdown' "$log"
            if grep -Fq 'Gensokyo: PANIC:' "$log"; then cat "$log"; exit 1; fi
            python3 scripts/check-memory.py "$arch" 1G "$log"
        else
            grep -Fq 'Gensokyo: PANIC:' "$log"
            grep -Fq 'intentional boot panic' "$log"
            if grep -Fq 'Gensokyo: boot ok' "$log"; then cat "$log"; exit 1; fi
        fi
        echo "PASS: $arch/$mode (exit=$status, log=$log)"
    done
done

for arch in riscv64 loongarch64; do
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    for profile in release debug; do
        for kind in illegal breakpoint; do
            bash scripts/build.sh "$arch" "$profile" "trap-$kind"
            log="logs/$arch-trap-$kind-$profile.log"
            status=0
            timeout --foreground 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
            if [[ "$status" != 0 && "$status" != 1 ]]; then cat "$log"; exit 1; fi
            if ! python3 scripts/check-trap.py "$arch" "$kind" "$log" "$kernel"; then
                cat "$log"; exit 1
            fi
        done
    done
done

for arch in riscv64 loongarch64; do
    bash scripts/build.sh "$arch" debug
    log="logs/$arch-boot-debug.log"
    status=0
    timeout --foreground 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
    grep -Fq "Gensokyo: boot ok (arch=$arch)" "$log"
    grep -Fq 'Gensokyo: BSS/data checks passed' "$log"
    grep -Fq 'Gensokyo: shutdown' "$log"
    if grep -Fq 'Gensokyo: PANIC:' "$log"; then cat "$log"; exit 1; fi
    echo "PASS: $arch/debug boot (log=$log)"
    python3 scripts/check-memory.py "$arch" 1G "$log"
done
# Leave the competition-named ELF files as normal boot builds, not panic builds.
make all
python3 scripts/check-elf.py

dd if=/dev/zero of=logs/initrd.bin bs=65536 count=1 status=none
for arch in riscv64 loongarch64; do
    memory=1G
    # QEMU LA direct boot compares the physical initrd end against ram_size.
    # Use enough RAM for the numeric high-memory address in this loader path.
    if [[ "$arch" == loongarch64 ]]; then memory=4G; fi
    log="logs/$arch-initrd-$memory.log"
    status=0
    MEMORY="$memory" INITRD=logs/initrd.bin timeout --foreground 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
    grep -Fq 'Gensokyo: boot ok' "$log"
    if ! python3 scripts/check-memory.py "$arch" "$memory" "$log" 65536; then
        cat "$log"; exit 1
    fi
done

# Probe the same physical boot layout at two additional RAM sizes. Each QEMU
# instance is still single-core; this does not claim SMP or real-board support.
for arch in riscv64 loongarch64; do
    for memory in 512M 2G; do
        log="logs/$arch-boot-$memory.log"
        status=0
        MEMORY="$memory" timeout --foreground 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
        grep -Fq "Gensokyo: boot ok (arch=$arch)" "$log"
        grep -Fq 'Gensokyo: BSS/data checks passed' "$log"
        grep -Fq 'Gensokyo: shutdown' "$log"
        if grep -Fq 'Gensokyo: PANIC:' "$log"; then cat "$log"; exit 1; fi
        echo "PASS: $arch/boot with $memory RAM (log=$log)"
        python3 scripts/check-memory.py "$arch" "$memory" "$log"
    done
done

for arch in riscv64 loongarch64; do
    bash scripts/build.sh "$arch" release memory-stress
    for memory in 512M 1G 2G; do
        log="logs/$arch-memory-stress-$memory.log"
        status=0
        MEMORY="$memory" timeout --foreground 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
        grep -Fq 'Gensokyo: boot ok' "$log"
        if ! python3 scripts/check-memory.py "$arch" "$memory" "$log"; then
            cat "$log"; exit 1
        fi
    done
done
make all
