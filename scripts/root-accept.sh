#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 -m unittest discover -s tests/regression -v
make check
for target in riscv64imac-unknown-none-elf loongarch64-unknown-none-softfloat; do
    cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target "$target" --features contest -- -D warnings
done
bash scripts/persistent-probe.sh
bash scripts/fd-probe.sh
bash scripts/metadata-probe.sh
bash scripts/vm-probe.sh
make all
