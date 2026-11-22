#!/usr/bin/env python3
from pathlib import Path
import re
import sys
text=Path(sys.argv[1]).read_text()
for marker in ('anonymous, no-access, protection faults, holes, fixed and fork isolation',
               'real file copy, zero tail, unchanged offset, private write, close and EOF signals',
               'executable transition, kernel isolation and reservation cleanup'):
    assert text.count('VM '+marker+' OK\n')==1,marker
assert text.count('VM PROBE COMPLETE\n')==1
assert 'VM FAIL' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'disk suite result: /musl/basic/vm_probe: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
assert 'process family children=8 reaped=9' in text
accounts=re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$',text,re.M)
assert len(accounts)==1
before,after,live,ha,hb=accounts[0]
assert before==after and live=='0' and ha==hb
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
print('PASS: anonymous/file-private VM ownership, real protections/execution, fixed/hole semantics, private fork, EOF signals and reclamation')
