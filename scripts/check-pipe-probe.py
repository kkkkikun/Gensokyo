#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for label in ("flags/bytes/atomicity/rollback/last-close", "blocking fork transfer and EOF", "blocked reader wakeup", "bounded completed-call fairness", "SIGPIPE/pair-allocation/reuse"):
    assert text.count("PIPE " + label + " OK\n") == 1, label
assert text.count("PIPE PROBE COMPLETE\n") == 1
assert not any(s in text for s in ("PIPE FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/pipe_normal: exited=0" in text
assert "disk suite result: /musl/basic/pipe_deadlock: timed-out" in text
assert text.count("unsupported syscalls count=0 first=0 last=0") == 2
assert any(int(n) >= 2 for n in re.findall(r"blocked pipe calls: (\d+)", text))
assert "process family children=4 reaped=5" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 2
assert all(a == b and live == "0" and h1 == h2 for a,b,live,h1,h2 in accounts)
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: real pipe bytes, blocking continuations, atomic writes, default SIGPIPE, EOF, deadlock budget and reclamation")
