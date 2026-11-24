#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for marker in ("OWNER identity/metadata/fchownat/readonly/fork/fcntl OK", "OWNER pipe status flags and reclamation OK", "OWNER PROBE COMPLETE"):
    assert text.count(marker + "\n") == 1, marker
assert not any(s in text for s in ("OWNER FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/owner_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=1 reaped=2" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: real owner metadata, six-argument file event, fcntl sharing/local flags, lower read-only and reclamation")
