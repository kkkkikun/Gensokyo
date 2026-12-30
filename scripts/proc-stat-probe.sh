#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs
directory=$(mktemp -d logs/proc-stat.XXXXXXXX)
chmod 755 "$directory"

for arch in riscv64 loongarch64; do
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
        -T "$script" tests/user/proc-stat.c -o "$output/probe.elf"
    bash scripts/build.sh "$arch" release contest
    image="$PWD/$output/disk.img"
    truncate -s 16M "$image"
    mke2fs -t ext4 -b 4096 -F "$image" >"$output/mkfs.log" 2>&1
    printf 'mkdir /musl\nmkdir /musl/basic\nwrite %s /musl/basic/proc_stat_probe\n' \
        "$output/probe.elf" >"$output/debugfs.commands"
    debugfs -w -f "$output/debugfs.commands" "$image" >"$output/debugfs.log" 2>&1
    sha256sum "$kernel" "$output/probe.elf" "$image" >"$output/inputs.sha256"
    before=$(sha256sum "$image" | cut -d' ' -f1)
    env DISK="$image" INITRD= QEMU_SMP=1 MEMORY=1G QEMU_DISK_READONLY=1 \
        timeout --foreground --kill-after=2s 30s bash scripts/run.sh "$arch" >"$output/serial.log" 2>&1
    [[ "$(sha256sum "$image" | cut -d' ' -f1)" == "$before" ]]
    python3 -B - "$output/serial.log" "$arch" <<'PY'
from pathlib import Path
import re
import sys

sys.path.insert(0, "scripts")
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text()
arch = sys.argv[2]
def fail_context():
    hits = [
        line for line in text.splitlines()
        if any(k in line for k in ("PROC STAT FAIL", "PANIC:", "TRAP ", "exited=", "Exited("))
    ]
    tail = text.splitlines()[-40:]
    return (
        f"arch={arch}\n"
        + "=== matched failure lines ===\n"
        + "\n".join(hits[-20:])
        + "\n=== serial tail ===\n"
        + "\n".join(tail)
    )
assert "PROC STAT FAIL" not in text and "Gensokyo: PANIC:" not in text, fail_context()
assert text.count("PROC STAT R S Z AND REAP OK\n") == 1
assert text.count("PROC PARENT WAIT S OK\n") == 1
assert text.count("Gensokyo: realtime clock anchored to RTC\n") == 1
assert text.count("RTC REALTIME TIMEVAL AND ABSOLUTE SLEEP OK\n") == 1
assert text.count("CLOCK SLEEP RELATIVE ABSOLUTE CONCURRENT AND KILL OK\n") == 1
assert text.count("CPUINFO AND CLOCK RESOLUTION OK\n") == 1
assert text.count("NULL ZERO CHAR STAT AND DEVICE IO OK\n") == 1
assert text.count("DEV SHM CREATE MAP UNLINK OK\n") == 1
assert text.count("IPV4 LOOPBACK UDP TCP FLAGS AND TIMEOUT OK\n") == 1
assert text.count("BOOT RAMFS FOUR MIB AND AGGREGATE QUOTA OK\n") == 1
assert text.count("SYSV SHM SYNC FORK STAT RMID AND REAP OK\n") == 1
assert text.count("SCHED RT MLOCK AND UNIX SOCKETPAIR OK\n") == 1
assert text.count("MKDIR ROOT EEXIST AND CAUGHT SIGUSR1 OK\n") == 1
assert text.count("RO SHARED MMAP AND CAUGHT SIGSEGV RECOVERY OK\n") == 1
assert text.count("LARGE WRITE AND SENDFILE FILE PIPE SOCKET OK\n") == 1
assert text.count("LARGE READ RAM DISK FAULT EOF AND SHARED OFFSET OK\n") == 1
assert text.count("MREMAP PRIVATE GROW MOVE SHRINK AND GUARD OK\n") == 1
assert text.count("EXEC PROC SELF EXE AND PID EXE OK\n") == 1
assert text.count("MASKED TERM REACHED UNBLOCK\n") == 1
assert text.count("DEFAULT TERM INT MASK IGNORE REAP OK\n") == 1
assert text.count("SIGINT FRAME SIGRETURN EINTR REMAINDER AND BAD FRAME OK\n") == 1
assert text.count("EMPTY PPOLL TIMEOUT SIGNAL MASK AND REAP OK\n") == 1
assert text.count("PIPE PPOLL READ WRITE HUP ERR TIMEOUT AND SIGNAL OK\n") == 1
assert text.count("PSELECT SETS EOF TIMEOUT AND SIGNAL MASK OK\n") == 1
assert text.count("PIPE F_GETPIPE_SZ AND FIONREAD OK\n") == 1
assert text.count("CAUGHT SIGPIPE WRITE BLOCK UNBLOCK IGN AND DFL OK\n") == 1
assert text.count("FUTEX SHARED PRIVATE BITSET TIMEOUT EINTR AND ERRORS OK\n") == 1
assert text.count("FUTEX REQUEUE COUNTS FIFO BITSET AND DEADLINE OK\n") == 1
assert text.count("SHARED ANON MMAP FORK MPROTECT AND FUTEX OK\n") == 1
assert "disk suite result: /musl/basic/proc_stat_probe: exited=0" in text
assert "process family children=39 reaped=40" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert namespace_heap_verified(text)
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
assert f"boot ok (arch={arch})" in text and "Gensokyo: shutdown" in text
print(f"PASS: {arch} pipe queries, pselect6/ppoll readiness, signals and reap")
PY
done
echo "PROC STAT PROBE OK ($directory)"
