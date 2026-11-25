#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for marker in (
    "READV file/cursor/errors/alias/disk OK",
    "READV pipe/block/eof/prefix OK",
    "READV PROBE COMPLETE",
):
    assert text.count(marker + "\n") == 1, marke
assert not any(s in text for s in ("READV FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/readv_normal: exited=0" in text
assert "disk suite result: /musl/basic/readv_deadlock: timed-out" in text
assert text.count("unsupported syscalls count=0 first=0 last=0") == 2
assert any(int(n) >= 2 for n in re.findall(r"blocked pipe calls: (\d+)", text))
assert "process family children=3 reaped=4" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 2
assert all(a == b and live == "0" for a, b, live, _h1, _h2 in accounts)
assert accounts[1][3] == accounts[1][4]
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: readv file/cursor/alias/disk, pipe blocking/EOF/prefix fault, deadlock timeout and reclamation")
