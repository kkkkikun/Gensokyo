#!/usr/bin/env bash
# Verify that the unmodified default kernels (`kernel-rv`, `kernel-la`) and
# offline-built auxiliary FAT32 images (`disk.img`, `disk-la.img`) pass all
# basic tests including `mount` and `umount` on both official pre-20250615
# disks, while preserving single-disk MBR FAT32 and minimal-disk degradation.
set -euo pipefail
cd "$(dirname "$0")/.."

make all

mkdir -p logs
evidence=$(mktemp -d logs/aux-disk.XXXXXXXX)
chmod 755 "$evidence"
runtime=$(mktemp -d)
cleanup() {
    rm -f -- "$runtime/disk.img"
    rmdir -- "$runtime" 2>/dev/null || true
}
trap cleanup EXIT

sha256sum kernel-rv kernel-la disk.img disk-la.img >"$evidence/artifacts.sha256"

for arch in riscv64 loongarch64; do
    case "$arch" in
        riscv64)
            asset=official-rv.img.xz
            digest=2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087
            aux=disk.img
            ;;
        loongarch64)
            asset=official-la.img.xz
            digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
            aux=disk-la.img
            ;;
    esac
    printf '%s  %s\n' "$digest" "$asset" | sha256sum -c - >"$evidence/$arch-asset.sha256"
    image="$runtime/disk.img"
    xz -dc -- "$asset" >"$image"
    chmod 444 "$image"
    before=$(sha256sum "$image" | cut -d ' ' -f 1)

    # Stop right after basic-glibc completes so this check stays fast (~15s/arch)
    # while running the exact unmodified make-all kernel binaries.
    log="$evidence/$arch.serial.log"
    python3 - "$arch" "$image" "$aux" "$log" <<'PY'
import os
import subprocess
import sys

arch, image, aux, log_path = sys.argv[1:5]
env = os.environ.copy()
env.update({
    "DISK": image,
    "AUX_DISK": aux,
    "INITRD": "",
    "QEMU_CONTEST_DEVICES": "1",
    "QEMU_DISK_READONLY": "1",
    "MEMORY": "1G",
    "QEMU_SMP": "1",
})
proc = subprocess.Popen(
    ["bash", "scripts/run.sh", arch],
    stdout=subprocess.PIPE,
    stderr=subprocess.STDOUT,
    env=env,
)
marker = b"#### OS COMP TEST GROUP END basic-glibc ####"
seen_end = False
with open(log_path, "wb") as out:
    assert proc.stdout is not None
    for line in proc.stdout:
        out.write(line)
        if marker in line:
            seen_end = True
            proc.terminate()
            break
try:
    proc.wait(timeout=10)
except subprocess.TimeoutExpired:
    proc.kill()
    proc.wait()
if not seen_end:
    sys.exit(f"{arch}: did not reach {marker.decode()}")
PY

    after=$(sha256sum "$image" | cut -d ' ' -f 1)
    [[ "$before" == "$after" ]] || { echo "$arch: read-only disk mutated!" >&2; exit 1; }
    rm -f -- "$image"

    python3 - "$arch" "$log" <<'PY'
import sys

arch, log_path = sys.argv[1:3]
text = open(log_path, "r", encoding="utf-8", errors="replace").read()

for group in ("basic-musl", "basic-glibc"):
    start = f"#### OS COMP TEST GROUP START {group} ####"
    end = f"#### OS COMP TEST GROUP END {group} ####"
    i = text.index(start)
    j = text.index(end, i)
    chunk = text[i:j]
    assert "START test_mount" in chunk, f"{arch} {group}: missing test_mount"
    assert "START test_umount" in chunk, f"{arch} {group}: missing test_umount"
    assert "mount return: 0" in chunk, f"{arch} {group}: mount did not return 0"
    assert "umount return: 0" in chunk, f"{arch} {group}: umount did not return 0"
    assert "Assert Fatal" not in chunk, f"{arch} {group}: assertion failed"
    assert "PANIC:" not in chunk, f"{arch} {group}: kernel panic"
print(f"PASS ({arch}): basic-musl and basic-glibc mount/umount returned 0 with auxiliary FAT32 disk")
PY
done

bash scripts/vfat-mount-probe.sh
bash scripts/contest-boot.sh
echo "AUX DISK CHECK COMPLETE ($evidence)"
