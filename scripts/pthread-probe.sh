#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/pthread-probe.XXXXXXXX)
chmod 755 "$directory"

if [[ $# == 0 ]]; then
    set -- riscv64 loongarch64
fi
for arch in "$@"; do
    [[ "$arch" == riscv64 || "$arch" == loongarch64 ]] || exit 2
    output="$directory/$arch"
    mkdir "$output"
    if [[ "$arch" == riscv64 ]]; then
        flags=(-march=rv64imac -mabi=lp64 -mno-relax -msmall-data-limit=0 -Wl,--no-relax)
        script=tests/user/user.ld
        kernel=kernel-rv
    else
        flags=(-mabi=lp64s -msoft-float -Wl,-z,max-page-size=4096,-z,common-page-size=4096)
        script=tests/user/user-la64.ld
        kernel=kernel-la
    fi
    "${arch}-linux-gnu-gcc" -O2 -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie "${flags[@]}" -Wl,--build-id=none \
        -T "$script" tests/user/pthread_clone.c -o "$output/probe.elf"
    # Phase 52 also runs this ABI check against a previously verified
    # kernel pair. Never silently rebuild over the selected diagnostics.
    case "${PTHREAD_PREBUILT:-0}" in
        0) bash scripts/build.sh "$arch" release contest ;;
        1) test -s "$kernel" ;;
        *) echo "PTHREAD_PREBUILT must be 0 or 1" >&2; exit 2 ;;
    esac
    image="$PWD/$output/disk.img"
    truncate -s 16M "$image"
    mke2fs -t ext4 -b 4096 -F "$image" >"$output/mkfs.log" 2>&1
    printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/pthread_probe\n' \
        "$output/probe.elf" >"$output/debugfs.commands"
    debugfs -w -f "$output/debugfs.commands" "$image" >"$output/debugfs.log" 2>&1
    sha256sum "$kernel" "$output/probe.elf" "$image" >"$output/inputs.sha256"
    before=$(sha256sum "$image" | cut -d ' ' -f 1)
    env DISK="$image" INITRD= QEMU_SMP="${PTHREAD_CPUS:-1}" MEMORY=1G QEMU_DISK_READONLY=1 \
        timeout --foreground --kill-after=2s 30s bash scripts/run.sh "$arch" >"$output/serial.log" 2>&1
    [[ "$(sha256sum "$image" | cut -d ' ' -f 1)" == "$before" ]]
    python3 -B - "$output/serial.log" "$arch" <<'PY'
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text().replace("\r\n", "\n")
arch = sys.argv[2]
assert "PTHREAD FAIL" not in text and "Gensokyo: PANIC:" not in text and "Gensokyo: TRAP " not in text
assert text.count("PTHREAD CLONE ABI AND CLEANUP OK\n") == 1
assert text.count("SIGTIMEDWAIT ABI AND CHILD REAP OK\n") == 1
assert text.count("PRIVATE FUTEX REQUEUE KEY ISOLATION OK\n") == 1
assert text.count("DIRECTED RT32 SI_TKILL FIFO AND FUTEX EINTR OK\n") == 1
assert text.count("DIRECTED RT33 SI_TKILL FIFO AND FUTEX EINTR OK\n") == 1
assert text.count("MEMBARRIER PRIVATE EXPEDITED THREAD AND FORK OK\n") == 1
assert "disk suite result: /musl/basic/pthread_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert namespace_heap_verified(text)
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
frames = re.findall(r"^Gensokyo: root namespace frames released: free=(\d+)->(\d+) balanced=(true|false)$", text, re.M)
assert len(frames) == 1 and frames[0][0] == frames[0][1] and frames[0][2] == "true"
assert f"boot ok (arch={arch})" in text and "Gensokyo: shutdown" in text
print(f"PASS: {arch} clone/clone3 CLONE_THREAD, TLS, futex clear_tid, tgkill, fork-from-thread, and exit_group")
PY
done
echo "PTHREAD PROBE OK ($directory)"
