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
assert text.count("ABI elf lifetime 36 concurrent forks OK\n") == 1
assert not any(
    s in text
    for s in (
        "ABI FAIL",
        "LIFETIME FAIL",
        "Gensokyo: PANIC:",
        "Gensokyo: TRAP ",
    )
)
assert (
    text.count(
        "Gensokyo: user elf: fork failures signal=0 files=0 data-frames=0 "
        "table-frames=0 vm-metadata=0 table-metadata=0 capacity=0 tid-fault=1"
    )
    == 1
)
assert text.count("Gensokyo: user elf: fork failures ") == 1
assert "disk suite result: /musl/basic/abi_compat: exited=0" in text
assert "disk suite result: /musl/basic/elf_lifetime: exited=0" in text
assert text.count("unsupported syscalls count=0 first=0 last=0") == 2
assert "process family children=7 reaped=8" in text
assert "process family children=36 reaped=37" in text
before_family = [
    int(v) for v in re.findall(r"before-family-free=(\d+)", text, re.M)
]
assert len(before_family) == 2 and all(v > 1_900_000 for v in before_family), before_family
peaks = [int(v) for v in re.findall(r"heap peak-used=(\d+)", text, re.M)]
assert len(peaks) == 2 and peaks[1] < 1_400_000, peaks
assert text.count("heap-audit=namespace-lifetime") == 2
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 2
assert all(a == b and live == "0" for a, b, live, _h1, _h2 in accounts)
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: AT_EMPTY_PATH, /proc/meminfo, ioctl, sched_getaffinity, signals, fork isolation, and ELF buffer lifetime")
