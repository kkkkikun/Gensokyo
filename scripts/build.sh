#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:-riscv64}
profile=${2:-release}
features=${3:-}
case "$arch" in
    riscv64) target=riscv64imac-unknown-none-elf; output=kernel-rv ;;
    loongarch64) target=loongarch64-unknown-none-softfloat; output=kernel-la ;;
    *) echo "Unsupported architecture: $arch" >&2; exit 2 ;;
esac
case "$profile" in
    release) profile_args=(--release) ;;
    debug) profile_args=() ;;
    *) echo 'PROFILE must be release or debug' >&2; exit 2 ;;
esac
feature_args=()
if [[ -n "$features" ]]; then feature_args=(--features "$features"); fi
export RUSTUP_TOOLCHAIN=nightly-2025-05-20
# Restore exact original registered inputs after hidden-file filtering. Cargo
# must validate its full manifests; no hashes or file entries are removed.
python3 scripts/prepare-vendor.py
cargo build --config config/cargo.toml --offline --locked \
    --target "$target" "${profile_args[@]}" "${feature_args[@]}"
cp "${CARGO_TARGET_DIR:-target}/$target/$profile/gensokyo" "$output"
echo "Built $output ($target, $profile, features=${features:-none})"
