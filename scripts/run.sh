#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:-riscv64}
gdb=${2:-0}
memory=${MEMORY:-1G}
smp=${QEMU_SMP:-1}
[[ "$smp" =~ ^[1-8]$ ]] || { echo 'QEMU_SMP must be 1..8' >&2; exit 2; }
network_args=(-nic none)
case "${QEMU_CONTEST_DEVICES:-0}" in
    0) ;;
    1)
        # Match the contest's network/RTC device presence, without host-port
        # forwarding. The remote container remains network-isolated.
        if [[ "$arch" == riscv64 ]]; then
            network_args=(-netdev user,id=net -device virtio-net-device,netdev=net -rtc base=utc)
        else
            network_args=(-netdev user,id=net0 -device virtio-net-pci,netdev=net0 -rtc base=utc)
        fi
        ;;
    *) echo 'QEMU_CONTEST_DEVICES must be 0 or 1' >&2; exit 2 ;;
esac
dtb_args=()
if [[ -n "${QEMU_DTB:-}" ]]; then
    [[ -f "$QEMU_DTB" ]] || { echo 'Custom probe DTB missing' >&2; exit 2; }
    dtb_args=(-dtb "$QEMU_DTB")
fi
initrd_args=()
if [[ -n "${INITRD:-}" ]]; then initrd_args=(-initrd "$INITRD"); fi
debug_args=()
trace_args=()
if [[ -n "${QEMU_TRACE:-}" ]]; then trace_args=(-d int -D "$QEMU_TRACE"); fi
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
# An optional raw disk, read-only by default. The explicit writable-backend
# probe is restricted to copies inside this project's logs; never offer a
# personal/external image writable just to imitate platform flags.
disk_args=()
if [[ -n "${DISK:-}" ]]; then
    [[ -f "$DISK" ]] || { echo "The disk does not exist: $DISK" >&2; exit 2; }
    case "${QEMU_DISK_READONLY:-1}" in
        1) disk_readonly=on ;;
        0)
            case "$(realpath "$DISK")" in
                "$PWD"/logs/*) ;;
                *) echo 'Writable-backend probes require a copy inside project logs' >&2; exit 2 ;;
            esac
            disk_readonly=off
            ;;
        *) echo 'QEMU_DISK_READONLY must be 0 or 1' >&2; exit 2 ;;
    esac
    if [[ "$arch" == riscv64 ]]; then
        disk_args=(-drive "file=$DISK,if=none,format=raw,id=virtio0,readonly=$disk_readonly"
                   -device virtio-blk-device,drive=virtio0,bus=virtio-mmio-bus.0)
    else
        disk_args=(-drive "file=$DISK,if=none,format=raw,id=x0,readonly=$disk_readonly"
                   -device virtio-blk-pci,drive=x0)
    fi
fi
aux_disk_args=()
if [[ -n "${AUX_DISK:-}" ]]; then
    [[ -f "$AUX_DISK" ]] || { echo "The auxiliary disk does not exist: $AUX_DISK" >&2; exit 2; }
    if [[ "$arch" == riscv64 ]]; then
        aux_disk_args=(-drive "file=$AUX_DISK,if=none,format=raw,id=x1,readonly=on"
                       -device virtio-blk-device,drive=x1,bus=virtio-mmio-bus.1)
    else
        aux_disk_args=(-drive "file=$AUX_DISK,if=none,format=raw,id=x1,readonly=on"
                       -device virtio-blk-pci,drive=x1)
    fi
fi
args=(-machine virt -kernel "$kernel" -m "$memory" -smp "$smp"
      -nographic -no-reboot
      "${firmware[@]}" "${dtb_args[@]}" "${debug_args[@]}" "${initrd_args[@]}" "${trace_args[@]}"
      "${disk_args[@]}" "${aux_disk_args[@]}" "${network_args[@]}")
# The command is printed, so that a run can be repeated by hand.
printf 'QEMU command: %s' "$qemu" >&2
printf ' %q' "${args[@]}" >&2
printf '\n' >&2
exec "$qemu" "${args[@]}"
