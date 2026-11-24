#!/usr/bin/env python3
from pathlib import Path
import re,sys
from resource_accounting import namespace_heap_verified
text=Path(sys.argv[1]).read_text(encoding="utf-8")
assert namespace_heap_verified(text)
assert text.count("EXEC USER PAYLOAD BEGIN\n")==1 and text.count("EXEC USER PAYLOAD END\n")==1
payload=text.split("EXEC USER PAYLOAD BEGIN\n",1)[1].split("EXEC USER PAYLOAD END\n",1)[0]
assert "Gensokyo:" not in payload, "kernel diagnostics polluted exec user output"
for marker in ("EXEC preparation errors preserve old image/FD/signals OK", "EXEC replacement argv/env/aux/identity/FD/signals OK", "EXEC fork/exec parent isolation/setpgid/reap OK", "EXEC PROBE COMPLETE"):
    assert text.count(marker+"\n")==1,marker
assert not any(s in text for s in ("EXEC FAIL", "Gensokyo: PANIC:", "Gensokyo: TRAP "))
assert "disk suite result: /musl/basic/exec_probe: exited=0" in text
assert "unsupported syscalls count=0 first=0 last=0" in text
assert "process family children=1 reaped=2" in text
accounts=re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$",text,re.M)
assert len(accounts)==1 and accounts[0][0]==accounts[0][1] and accounts[0][2]=="0"
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: exec failure isolation, replacement vectors/context/FD/signal and parent identity lifecycle")
