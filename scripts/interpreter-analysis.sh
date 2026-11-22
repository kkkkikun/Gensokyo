#!/usr/bin/env bash
# Disassemble the preserved original interpreter; it is data, never executed
# on the server host. QEMU execution remains the separate platform task.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/interpreter-analysis.XXXXXXXX)
chmod 755 "$directory"
input=tests-artifacts/interpreter-analysis/ld-riscv64.so
sha256sum "$input" >"$directory/input.sha256"
riscv64-linux-gnu-objdump -d --start-address=0x13280 --stop-address=0x13370 "$input" >"$directory/fault-code.log"
riscv64-linux-gnu-readelf -Ws "$input" >"$directory/symbols.log"
echo "ORIGINAL INTERPRETER DISASSEMBLY COMPLETE ($directory)"
