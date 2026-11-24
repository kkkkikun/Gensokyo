#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for marker in ("JOB groups/fork/permissions/group-wait/SIGKILL OK", "JOB sessions and immutable supervisor OK", "JOB wait snapshot/blocked cleanup/self-kill OK", "JOB killed blocked pipe releases endpoint OK", "JOB PROBE COMPLETE"):
    assert text.count(marker + "\n") == 1, marker
assert not any(s in text for s in ("JOB FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/job_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=7 reaped=8" in text
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0"
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: real groups/sessions, supervisor, fork inheritance, wait group snapshot, SIGKILL and cleanup")
