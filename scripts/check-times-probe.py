#!/usr/bin/env python3
from pathlib import Path
import re,sys
from resource_accounting import namespace_heap_verified
text=Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
for marker in ("TIMES user/kernel partition and ABI errors OK","TIMES fork/blocked/zombie/wait-EFAULT ownership OK","TIMES waited descendants accumulate once OK","TIMES exec cumulative accounting OK","TIMES PROBE COMPLETE"):
 assert text.count(marker+"\n")==1,marker
assert not any(s in text for s in ("TIMES FAIL","Gensokyo: PANIC:","Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/times_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=3 reaped=4" in text
accounts=re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$",text,re.M)
assert len(accounts)==1 and accounts[0][0]==accounts[0][1] and accounts[0][2]=="0"
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: CPU user/system partition, blocked exclusion, fork zero, wait ownership, descendants and exec retention")
