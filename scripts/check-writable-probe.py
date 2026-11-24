#!/usr/bin/env python3
"""Validate real writable user execution, then whole-family resource release."""
from pathlib import Path
import re
import sys

text = Path(sys.argv[1]).read_text(encoding="utf-8")
for marker in (
    "WRITABLE bytes/truncate/append/access/umask/error-prefix OK",
    "WRITABLE fork/open-unlink/recreate/fd-capacity/reclaim OK",
    "WRITABLE PROBE COMPLETE",
):
    assert text.count(marker + "\n") == 1, marker
assert not any(word in text for word in ("WRITABLE FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/writable_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=1 reaped=2" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1
before, after, live, heap_before, heap_after = accounts[0]
assert before == after and live == "0" and heap_before == heap_after
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: real RAM file syscalls, fork/shared descriptions, open-unlink, error rollback and reclamation")
