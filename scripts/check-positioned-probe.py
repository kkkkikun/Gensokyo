#!/usr/bin/env python3
from pathlib import Path
import re,sys
from resource_accounting import namespace_heap_verified
text=Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for marker in ("POSITIONED bytes/offset/mode/stream/append/disk OK","POSITIONED fault rollback and bounded short IO OK","POSITIONED fork shared description invariants OK","POSITIONED PROBE COMPLETE"):
 assert text.count(marker+"\n")==1,marker
assert not any(s in text for s in ("POSITIONED FAIL","Gensokyo: PANIC:","Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/positioned_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=1 reaped=2" in text
accounts=re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$",text,re.M)
assert len(accounts)==1 and accounts[0][0]==accounts[0][1] and accounts[0][2]=="0"
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: positioned bytes, offset isolation, error side effects, append, actual disk, fork and cleanup")
