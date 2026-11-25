#!/usr/bin/env bash
# Read the actual loader/library files from the same immutable official input.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs tests-artifacts
directory=$(mktemp -d logs/platform-inspect.XXXXXXXX)
runtime=$(mktemp -d tests-artifacts/platform-runtime.XXXXXXXX)
chmod 755 "$directory" "$runtime"
cleanup() {
    chmod -R u+w "$runtime" 2>/dev/null || true
    rm -rf -- "$runtime"
}
trap cleanup EXIT
printf '%s  official-rv.img.xz\n' 2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087 | sha256sum -c - >"$directory/input-check.log"
image="$runtime/official.img"
xz --decompress --stdout official-rv.img.xz >"$image"
chmod 444 "$image"
for flavor in musl glibc; do
    debugfs -R "ls -l /$flavor/lib" "$image" >"$directory/$flavor-lib.log" 2>&1
    for name in ld-linux-riscv64-lp64d.so.1 libc.so libc.so.6 ld-musl-riscv64.so.1; do
        debugfs -R "stat /$flavor/lib/$name" "$image" >"$directory/$flavor-$name.stat.log" 2>&1
        destination="$directory/$flavor-$name"
        debugfs -R "dump /$flavor/lib/$name $destination" "$image" >"$directory/$flavor-$name.dump.log" 2>&1
        if [[ -s "$destination" ]]; then
            riscv64-linux-gnu-readelf -h -l -d -r "$destination" >"$directory/$flavor-$name.elf.log" 2>&1 || true
            sha256sum "$destination" >>"$directory/inputs.sha256"
        fi
    done
done
sha256sum "$image" >>"$directory/inputs.sha256"
echo "OFFICIAL LOADER INVENTORY COMPLETE ($directory)"
