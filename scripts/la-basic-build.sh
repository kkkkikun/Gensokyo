#!/usr/bin/env bash
# Build clean self-adapted LoongArch64 static LP64D test ELFs from the
# read-only snapshot under tests-artifacts/official-basic without modifying it.
# Usage: bash scripts/la-basic-build.sh <out_dir> <program...>
set -euo pipefail
cd "$(dirname "$0")/.."

out_dir=${1:?usage: la-basic-build.sh <out_dir> <program...>}
shift
if [[ "$#" -eq 0 ]]; then
    set -- write getpid uname brk gettimeofday sleep fstat
fi

src_orig=tests-artifacts/official-basic/basic/user
[[ -d "$src_orig" ]] || { echo "missing official snapshot: $src_orig" >&2; exit 2; }

mkdir -p "$out_dir"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

cp -r "$src_orig/include" "$src_orig/lib" "$src_orig/src" "$work/"
cp "$work/lib/arch/loongarch64/syscall_ids.h.in" "$work/lib/syscall_ids.h"
sed -n -e 's/__NR_/SYS_/p' "$work/lib/arch/loongarch64/syscall_ids.h.in" >>"$work/lib/syscall_ids.h"

cflags=(
    -O2 -fno-builtin -nostdinc -fno-stack-protector
    -mabi=lp64d -mdouble-float
    "-I$work/include" "-I$work/lib" "-I$work/lib/arch/loongarch64"
)
objs=()
for src in "$work/lib/"*.c "$work/lib/arch/loongarch64/crt.S" "$work/lib/arch/loongarch64/clone.s"; do
    obj="$work/$(basename "$src").o"
    loongarch64-linux-gnu-gcc "${cflags[@]}" -c "$src" -o "$obj"
    objs+=("$obj")
done

for program in "$@"; do
    app="$work/src/oscomp/$program.c"
    [[ -f "$app" ]] || { echo "missing official source: $app" >&2; exit 2; }
    app_obj="$work/$program.o"
    out_elf="$out_dir/$program.elf"
    loongarch64-linux-gnu-gcc "${cflags[@]}" -c "$app" -o "$app_obj"
    loongarch64-linux-gnu-gcc -nostdlib -static -no-pie \
        -Wl,--build-id=none,-z,max-page-size=4096,-z,common-page-size=4096,-Ttext=0x10000 \
        -T "$work/lib/arch/loongarch64/user.ld" \
        "$app_obj" "${objs[@]}" -o "$out_elf"
done
cp "$work/src/oscomp/text.txt" "$out_dir/text.txt"
