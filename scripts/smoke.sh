#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
known_failures=0
for arch in riscv64 loongarch64; do
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    for mode in boot panic bss-failure; do
        features=
        if [[ "$mode" == panic ]]; then features=boot-panic; fi
        if [[ "$mode" == bss-failure ]]; then features=boot-skip-bss-clear; fi
        bash scripts/build.sh "$arch" release "$features"
        log="logs/$arch-$mode.log"
        status=0
        timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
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
            python3 scripts/check-paging.py "$arch" normal "$log" "$kernel"
        else
            python3 scripts/check-heap.py "$arch" "$log"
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
            timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
            if [[ "$status" != 0 && "$status" != 1 ]]; then cat "$log"; exit 1; fi
            if ! python3 scripts/check-trap.py "$arch" "$kind" "$log" "$kernel"; then
                cat "$log"; exit 1
            fi
            python3 scripts/check-heap.py "$arch" "$log"
        done
    done
done

for arch in riscv64 loongarch64; do
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    for profile in release debug; do
        for kind in unmapped text-write ro-write noexec; do
            bash scripts/build.sh "$arch" "$profile" "paging-$kind"
            log="logs/$arch-paging-$kind-$profile.log"
            status=0
            if [[ "$arch/$kind" == loongarch64/noexec ]]; then
                # QEMU 10.0.2 recursively fetches BADI from the NX page before
                # entering EENTRY. Cap traces at 256 KiB and forbid core dumps.
                QEMU_TRACE="${log%.log}.qemu.log" timeout --foreground --kill-after=2s 15s \
                    bash -c 'ulimit -c 0; ulimit -f 256; exec bash scripts/run.sh loongarch64' \
                    >"$log" 2>&1 || status=$?
                if [[ "$status" == 124 || "$status" == 137 || "$status" == 153 ]]; then
                    if ! python3 scripts/check-paging.py "$arch" "$kind" "$log" "$kernel" --known-qemu-pnx; then
                        cat "$log"; exit 1
                    fi
                    known_failures=$((known_failures + 1))
                    continue
                fi
            else
                timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
            fi
            if [[ "$status" != 0 && "$status" != 1 ]]; then cat "$log"; exit 1; fi
            if ! python3 scripts/check-paging.py "$arch" "$kind" "$log" "$kernel"; then
                cat "$log"; exit 1
            fi
        done
    done
done

for arch in riscv64 loongarch64; do
    for profile in release debug; do
        bash scripts/build.sh "$arch" "$profile" heap-oom
        log="logs/$arch-heap-oom-$profile.log"
        status=0
        timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$status" != 0 && "$status" != 1 ]]; then cat "$log"; exit 1; fi
        if ! python3 scripts/check-heap.py "$arch" "$log" oom; then cat "$log"; exit 1; fi
    done
done

for arch in riscv64 loongarch64; do
    bash scripts/build.sh "$arch" debug
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    log="logs/$arch-boot-debug.log"
    status=0
    timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
    grep -Fq "Gensokyo: boot ok (arch=$arch)" "$log"
    grep -Fq 'Gensokyo: BSS/data checks passed' "$log"
    grep -Fq 'Gensokyo: shutdown' "$log"
    if grep -Fq 'Gensokyo: PANIC:' "$log"; then cat "$log"; exit 1; fi
    echo "PASS: $arch/debug boot (log=$log)"
    python3 scripts/check-memory.py "$arch" 1G "$log"
    python3 scripts/check-paging.py "$arch" normal "$log" "$kernel"
done
# Leave the competition-named ELF files as normal boot builds, not panic builds.
make all
python3 scripts/check-elf.py

dd if=/dev/zero of=logs/initrd.bin bs=65536 count=1 status=none
for arch in riscv64 loongarch64; do
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    memory=1G
    # QEMU LA direct boot compares the physical initrd end against ram_size.
    # Use enough RAM for the numeric high-memory address in this loader path.
    if [[ "$arch" == loongarch64 ]]; then memory=4G; fi
    log="logs/$arch-initrd-$memory.log"
    status=0
    MEMORY="$memory" INITRD=logs/initrd.bin timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
    grep -Fq 'Gensokyo: boot ok' "$log"
    if ! python3 scripts/check-memory.py "$arch" "$memory" "$log" 65536; then
        cat "$log"; exit 1
    fi
    python3 scripts/check-paging.py "$arch" normal "$log" "$kernel"
done

# Probe the same physical boot layout at two additional RAM sizes. Each QEMU
# instance is still single-core; this does not claim SMP or real-board support.
for arch in riscv64 loongarch64; do
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    for memory in 512M 2G; do
        log="logs/$arch-boot-$memory.log"
        status=0
        MEMORY="$memory" timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
        grep -Fq "Gensokyo: boot ok (arch=$arch)" "$log"
        grep -Fq 'Gensokyo: BSS/data checks passed' "$log"
        grep -Fq 'Gensokyo: shutdown' "$log"
        if grep -Fq 'Gensokyo: PANIC:' "$log"; then cat "$log"; exit 1; fi
        echo "PASS: $arch/boot with $memory RAM (log=$log)"
        python3 scripts/check-memory.py "$arch" "$memory" "$log"
        python3 scripts/check-paging.py "$arch" normal "$log" "$kernel"
    done
done

for arch in riscv64 loongarch64; do
    bash scripts/build.sh "$arch" release memory-stress
    kernel=kernel-rv
    if [[ "$arch" == loongarch64 ]]; then kernel=kernel-la; fi
    for memory in 512M 1G 2G; do
        log="logs/$arch-memory-stress-$memory.log"
        status=0
        MEMORY="$memory" timeout --foreground --kill-after=2s 15s bash scripts/run.sh "$arch" >"$log" 2>&1 || status=$?
        if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
        grep -Fq 'Gensokyo: boot ok' "$log"
        if ! python3 scripts/check-memory.py "$arch" "$memory" "$log"; then
            cat "$log"; exit 1
        fi
        python3 scripts/check-paging.py "$arch" normal "$log" "$kernel"
    done
done
# Directed nested supervisor trap. The run is fatal by design: it observes
# that a nested trap builds its frame below the live outer frame. It runs in
# its own QEMU instance so the normal probes stay untouched.
nested_trap_cases=0
bash scripts/build.sh riscv64 release trap-nested
log="logs/riscv64-trap-nested-release.log"
status=0
timeout --foreground --kill-after=2s 15s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
if [[ "$status" != 0 && "$status" != 1 ]]; then cat "$log"; exit 1; fi
if ! python3 scripts/check-nested-trap.py "$log"; then cat "$log"; exit 1; fi
nested_trap_cases=$((nested_trap_cases + 1))

# Restricted user-mode probes (RISC-V only). They run in their own address
# space and must return to the kernel afterwards, so they are counted
# separately and do not change the 48 standard QEMU scenarios.
user_probe_cases=0
for profile in release debug; do
    bash scripts/build.sh riscv64 "$profile" user-probe
    log="logs/riscv64-user-probe-$profile.log"
    status=0
    timeout --foreground --kill-after=2s 60s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then cat "$log"; exit 1; fi
    grep -Fq 'Gensokyo: boot ok (arch=riscv64)' "$log"
    if ! python3 scripts/check-user.py "$log"; then cat "$log"; exit 1; fi
    user_probe_cases=$((user_probe_cases + 1))
done
make all
echo "QEMU cases: $((48 - known_failures)) passed, $known_failures known failures (XFAIL, not passes)"
echo "User-mode probe cases: $user_probe_cases passed (riscv64 only, counted separately)"
echo "Nested-trap cases: $nested_trap_cases passed (riscv64 only, counted separately)"
