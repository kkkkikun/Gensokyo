#!/usr/bin/env python3
from pathlib import Path
import re
import sys
text=Path(sys.argv[1]).read_text()
for label in ('real tid, stored head, size errors and output ordering','fork isolation, cross-task query and slice persistence','invalid user head, bounded cycle and unregister cleanup'):
    assert text.count('THREAD '+label+' OK\n')==1,label
assert text.count('THREAD PROBE COMPLETE\n')==1
assert 'THREAD FAIL' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'disk suite result: /musl/basic/thread_probe: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
assert 'process family children=3 reaped=4' in text
accounts=re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$',text,re.M)
assert len(accounts)==1
before,after,live,ha,hb=accounts[0]
assert before==after and live=='0' and ha==hb
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
print('PASS: actual per-task TID/robust registrations, fork isolation, queries/errors, bounded bad-list exit and reclamation')
