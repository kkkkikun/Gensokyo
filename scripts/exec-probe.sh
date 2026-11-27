#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/exec-probe.XXXXXXXX)
chmod 755 "$directory"
for kind in caller target; do
    flags=(); [[ "$kind" != target ]] || flags=(-DTARGET)
    riscv64-linux-gnu-gcc -O2 -g -ffreestanding -fno-builtin -fno-stack-protector \
        -nostdlib -nostartfiles -static -no-pie -march=rv64imafdc -mabi=lp64 -mno-relax -msmall-data-limit=0 \
        -Wl,--no-relax,--build-id=none -T tests/user/user.ld "${flags[@]}" tests/user/exec.c -o "$directory/$kind.elf"
done
riscv64-linux-gnu-gcc -O2 -ffreestanding -fno-builtin -fno-stack-protector -nostdlib -nostartfiles -static -no-pie -march=rv64imafdc -mabi=lp64 -mno-relax -msmall-data-limit=0 -Wl,--no-relax,--build-id=none -DTARGET tests/user/exec.c -o "$directory/interp-base.elf"
# Grow /exec_target beyond the old 1 MiB heap-buffer limit so execve proves streaming >1 MiB ELFs.
truncate -s 1310720 "$directory/target.elf"
python3 - "$directory" <<'PY'
from pathlib import Path
import sys,struct
p=Path(sys.argv[1]); b=bytearray((p/'interp-base.elf').read_bytes())
phoff=struct.unpack_from('<Q',b,32)[0];size,count=struct.unpack_from('<HH',b,54)
for i in range(count):
 off=phoff+i*size
 if struct.unpack_from('<I',b,off)[0]!=1:
  path=b'/missing-interpreter\0';struct.pack_into('<IIQQQQQQ',b,off,3,4,len(b),0,0,len(path),len(path),1);b.extend(path);break
else: raise RuntimeError('no spare program header')
(p/'bad-interp.elf').write_bytes(b)
PY
bash scripts/build.sh riscv64 release contest
image="$PWD/$directory/disk.img"
dd if=/dev/zero of="$image" bs=4096 count=4096 status=none
mke2fs -t ext4 -b 4096 -F "$image" 4096 >"$directory/mkfs.log" 2>&1
printf abcdef >"$directory/sample.bin"
printf invalid >"$directory/bad-elf"
printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /sample.bin\nwrite %s /bad-elf\nwrite %s /bad-interp\nwrite %s /musl/basic/exec_probe\nwrite %s /exec_target\nset_inode_field /bad-elf mode 0100755\nset_inode_field /bad-interp mode 0100755\n' "$directory/sample.bin" "$directory/bad-elf" "$directory/bad-interp.elf" "$directory/caller.elf" "$directory/target.elf" >"$directory/debugfs.commands"
printf '#! /exec_middle inner words\n' >"$directory/script"
printf '#!/exec_target outer words\n' >"$directory/middle"
printf '#!/script_missing\n' >"$directory/missing"
printf '#!/script_loop\n' >"$directory/loop"
printf '#! \t\n' >"$directory/malformed"
for spec in 'script /musl/basic/exec_script' 'middle /exec_middle' 'missing /script_missing_interpreter' 'loop /script_loop' 'malformed /script_malformed'; do
    read -r file path <<<"$spec"
    printf 'write %s %s\nset_inode_field %s mode 0100755\n' "$directory/$file" "$path" "$path"
done >>"$directory/debugfs.commands"
debugfs -w -f "$directory/debugfs.commands" "$image" >"$directory/debugfs.log" 2>&1
sha256sum kernel-rv "$image" "$directory/"*.elf >"$directory/inputs.sha256"
before=$(sha256sum "$image" | cut -d' ' -f1)
env DISK="$image" INITRD= timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$directory/serial.log" 2>&1
[[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
python3 scripts/check-exec-probe.py "$directory/serial.log"
echo "EXEC USER PROBE OK ($directory)"
