#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for label in (
    "AT_EMPTY_PATH",
    "proc meminfo",
    "ioctl and sched_getaffinity",
    "signals and fork isolation",
    "clock_gettime, /tmp, prlimit64 and clone TIDs",
):
    assert text.count(f"ABI {label} OK\n") == 1, label
assert text.count("ABI PROBE COMPLETE\n") == 1
assert not any(s in text for s in ("ABI FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/abi_compat: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=7 reaped=8" in text
assert text.count("heap-audit=namespace-lifetime") == 1
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1
a, b, live, _h1, _h2 = accounts[0]
assert a == b and live == "0"
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: AT_EMPTY_PATH, /proc/meminfo, ioctl, sched_getaffinity, signals and fork isolation")
