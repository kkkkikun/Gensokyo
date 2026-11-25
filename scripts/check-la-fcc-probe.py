#!/usr/bin/env python3
from pathlib import Path
import re,sys
from resource_accounting import namespace_heap_verified
s=Path(sys.argv[1]).read_text()
assert namespace_heap_verified(s)
assert "FCC FAIL" not in s
assert s.count("FCC ALL EIGHT RESUME/FORK ISOLATION OK\n")==1
assert s.count("FCC FRESH ZERO OK\n")==2
for name in ['01_fcc_fork','03_fcc_fresh','05_fcc_fresh']:
 assert f"disk suite result: /musl/basic/{name}: exited=0" in s
assert "disk suite result: /musl/basic/02_fcc_fault: Faulted" in s
assert "disk suite result: /musl/basic/04_fcc_spin: timed-out" in s
assert "watchdog interrupt: code=0/ti" in s
assert s.count("watchdog disarmed: ecfg-after=0")==5
assert s.count("unsupported syscalls count=0 first=0 last=0")==5
rows=re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$",s,re.M)
assert len(rows)==5
assert all(a==b and c=="0" and d==e for a,b,c,d,e in rows)
assert "process family children=1 reaped=2" in s
assert "Gensokyo: PANIC:" not in s and "Gensokyo: shutdown" in s
print("PASS: all FCC bits fresh, direct/File/yield resume, fork isolation, fault/timeout cleanup")
