#!/usr/bin/env python3
"""Check actual same-boot execution and call unmodified upstream oracles."""
import argparse
import re
import subprocess
import sys
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("--arch", choices=("riscv64", "loongarch64"), default="riscv64")
parser.add_argument("log")
parser.add_argument("checkers")
parser.add_argument("programs", nargs="+")
args = parser.parse_args()

arch = args.arch
log, checkers, programs = args.log, args.checkers, args.programs
text = Path(log).read_text()
assert "-initrd" not in text
assert text.count("QEMU command:") == 1
assert "Gensokyo: PANIC:" not in text and "Gensokyo: TRAP " not in text
assert f"Gensokyo: boot ok (arch={arch})" in text and "Gensokyo: shutdown" in text
non_elf = 2 if arch == "riscv64" else 3
entries = len(programs) + (10 if arch == "riscv64" else 11)
fault_cause = 2 if arch == "riscv64" else 13
disarm_field = "sie-after=0" if arch == "riscv64" else "ecfg-after=0"
irq_marker = "Gensokyo: watchdog interrupt: code=5 " if arch == "riscv64" else "Gensokyo: watchdog interrupt: code=0/ti "
expected_total_pids = len(programs) + 4
assert f"Gensokyo: disk suite finished: exited-zero={len(programs)} failed=1 timed-out=3 rejected=1" in text
assert f"Gensokyo: disk suite discovery: directories=4 entries={entries} programs={expected_total_pids + 1} non-elf={non_elf} refused=0 limited=false" in text
begins = re.findall(r"^Gensokyo: disk suite begin: (.+)$", text, re.M)
assert begins == ["/musl/basic/rejected", "/musl/basic/faulted", "/musl/basic/spinning", "/musl/basic/zero-sp", "/musl/basic/long-sleep"] + ["/musl/basic/" + name for name in programs], begins
assert "Gensokyo: disk suite result: /musl/basic/rejected: rejected=" in text
assert f"Gensokyo: disk suite result: /musl/basic/faulted: Faulted(UserFault {{ cause: {fault_cause}," in text
accounts = re.findall(r"^Gensokyo: disk suite accounting: (.+): frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == len(begins)
for (path, before, after, live, heap_before, heap_after), expected in zip(accounts, begins):
    assert path == expected and before == after and live == "0" and heap_before == heap_after, path
identities = re.findall(r"the program runs as pid=(\d+) parent=(\d+)", text)
pids = [pid for pid, _ in identities]
parents = {parent for _, parent in identities}
assert len(parents) == 1 and "0" not in parents and not parents.intersection(pids)
assert len(pids) == expected_total_pids and len(set(pids)) == expected_total_pids
for name in ("spinning", "zero-sp", "long-sleep"):
    matches = re.findall(r"Gensokyo: disk suite result: /musl/basic/" + name + r": timed-out deadline=(\d+) observed=(\d+)", text)
    assert len(matches) == 1 and int(matches[0][1]) >= int(matches[0][0]), name
assert text.count(irq_marker) == 2
# `long-sleep` enters Family cooperative ClockSleeping (SYS_NANOSLEEP=101)
# and expires at the kernel loop head without resuming U-mode or hitting a
# U-mode timer IRQ (`irq_marker == 2` covers `spinning` and `zero-sp`).
long_sleep = text.split("Gensokyo: disk suite begin: /musl/basic/long-sleep\n", 1)[1]
long_sleep = long_sleep.split("Gensokyo: disk suite begin: ", 1)[0]
assert irq_marker not in long_sleep and "watchdog trap stack:" not in long_sleep
assert "Gensokyo: user elf: context resumptions: 0\n" in long_sleep
assert text.count("Gensokyo: watchdog armed: ") == expected_total_pids
assert text.count(f"Gensokyo: watchdog disarmed: {disarm_field}") == expected_total_pids
frames = re.findall(r"watchdog trap stack: frame=(0x[0-9a-f]+) size=(\d+) low=(0x[0-9a-f]+) high=(0x[0-9a-f]+) interrupted-sp=(0x[0-9a-f]+)", text)
assert len(frames) == 2 and int(frames[1][4], 16) == 0
for frame, size, low, high, _ in frames:
    assert int(size) > 0 and int(size) % 16 == 0 and int(frame, 16) % 16 == 0
    assert int(low, 16) <= int(frame, 16) and int(frame, 16) + int(size) <= int(high, 16)
for name in programs:
    assert "Gensokyo: disk suite result: /musl/basic/%s: exited=0" % name in text
    assert text.count("========== START test_%s ==========" % name) == 1
    assert text.count("========== END test_%s ==========" % name) == 1
    subprocess.run([sys.executable, "scripts/official-check.py", log, checkers, name], check=True)
print(f"PASS ({arch}): same-boot suite, distinct live identities, stable frame/heap accounting and upstream checkers")
