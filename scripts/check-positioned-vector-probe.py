#!/usr/bin/env python3
from pathlib import Path
import re
import sys

from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
arch = sys.argv[2]
assert namespace_heap_verified(text)
for marker in (
    "VPOSITIONED bytes/offset/mode/stream/append/disk OK",
    "VPOSITIONED fault rollback and bounded short IO OK",
    "VPOSITIONED fork shared description invariants OK",
    "VPOSITIONED V2 explicit and current offset, failures and pipe OK",
    "VPOSITIONED PROBE COMPLETE",
):
    assert text.count(marker + "\n") == 1, marker
assert not any(s in text for s in ("VPOSITIONED FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/positioned-vector_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=1 reaped=2" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
assert f"Gensokyo: boot ok (arch={arch})" in text and "Gensokyo: shutdown" in text
print(f"PASS: {arch} vector I/O, positioned/current cursors, faults, pipe, fork and cleanup")
