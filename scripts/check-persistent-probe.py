#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for label in ("creator wrote real bytes and inode; leaving file for next program", "verifier read prior inode/bytes, unlinked, preserved lower and left RAM state"):
    assert text.count("PERSIST " + label + "\n") == 1, label
assert not any(x in text for x in ("PERSIST FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert text.count("unsupported syscalls count=0 first=0 last=0") == 2
assert "disk suite result: /musl/basic/create_state: exited=0" in text
assert "disk suite result: /glibc/basic/check_state: exited=0" in text
assert "boot plan finished: groups-run=2" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 2
assert all(a == b and live == "0" for a, b, live, _, _ in accounts)
assert any(a != b for _, _, _, a, b in accounts), "probe must actually retain heap data"
assert text.count("heap-audit=namespace-lifetime") == 2
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: cross-program/group bytes and inode identity, lower readonly, task pages and final whole-namespace heap reclamation")
