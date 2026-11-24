#!/usr/bin/env python3
"""Check actual same-boot execution and call unmodified upstream oracles."""
import re
import subprocess
import sys
from pathlib import Path

log, checkers, *programs = sys.argv[1:]
text = Path(log).read_text()
assert "-initrd" not in text
assert text.count("QEMU command:") == 1
assert "Gensokyo: PANIC:" not in text and "Gensokyo: TRAP " not in text
assert "Gensokyo: boot ok (arch=riscv64)" in text and "Gensokyo: shutdown" in text
assert "Gensokyo: disk suite finished: exited-zero=6 failed=1 timed-out=3 rejected=1" in text
assert "Gensokyo: disk suite discovery: directories=4 entries=16 programs=11 non-elf=2 refused=0 limited=false" in text
begins = re.findall(r"^Gensokyo: disk suite begin: (.+)$", text, re.M)
assert begins == ["/musl/basic/rejected", "/musl/basic/faulted", "/musl/basic/spinning", "/musl/basic/zero-sp", "/musl/basic/long-sleep"] + ["/musl/basic/" + name for name in programs], begins
assert "Gensokyo: disk suite result: /musl/basic/rejected: rejected=" in text
assert "Gensokyo: disk suite result: /musl/basic/faulted: Faulted(UserFault { cause: 2," in text
accounts = re.findall(r"^Gensokyo: disk suite accounting: (.+): frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == len(begins)
for (path, before, after, live, heap_before, heap_after), expected in zip(accounts, begins):
    assert path == expected and before == after and live == "0" and heap_before == heap_after, path
identities = re.findall(r"the program runs as pid=(\d+) parent=(\d+)", text)
pids = [pid for pid, _ in identities]
parents = {parent for _, parent in identities}
assert len(parents) == 1 and "0" not in parents and not parents.intersection(pids)
assert len(pids) == 10 and len(set(pids)) == 10
for name in ("spinning", "zero-sp", "long-sleep"):
    matches = re.findall(r"Gensokyo: disk suite result: /musl/basic/" + name + r": timed-out deadline=(\d+) observed=(\d+)", text)
    assert len(matches) == 1 and int(matches[0][1]) >= int(matches[0][0]), name
assert text.count("Gensokyo: watchdog interrupt: code=5 ") == 2
assert text.count("Gensokyo: watchdog syscall boundary: ") == 1
assert text.count("Gensokyo: watchdog armed: ") == 10
assert text.count("Gensokyo: watchdog disarmed: sie-after=0") == 10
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
print("PASS: same-boot suite, distinct live identities, stable frame/heap accounting and upstream checkers")
