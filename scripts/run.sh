#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:-riscv64}
gdb=${2:-0}
memory=${MEMORY:-1G}
initrd_args=()
if [[ -n "${INITRD:-}" ]]; then initrd_args=(-initrd "$INITRD"); fi
debug_args=()
case "$gdb" in
    0) ;;
    1) debug_args=(-s -S) ;;
    *) echo 'GDB must be 0 or 1' >&2; exit 2 ;;
esac
case "$arch" in
    riscv64) qemu=qemu-system-riscv64; kernel=kernel-rv; firmware=(-bios default) ;;
    loongarch64) qemu=qemu-system-loongarch64; kernel=kernel-la; firmware=() ;;
    *) echo "Unsupported architecture: $arch" >&2; exit 2 ;;
esac
# Bring-up configuration only: not yet the complete competition device setup.
exec "$qemu" -machine virt -kernel "$kernel" -m "$memory" -smp 1 \
    -nographic -no-reboot -nic none "${firmware[@]}" "${debug_args[@]}" "${initrd_args[@]}"
