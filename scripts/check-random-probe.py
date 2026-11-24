#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified
p=Path(sys.argv[1])
for mode in ('seeded','unseeded'):
 text=(p/(mode+'.serial.log')).read_text(encoding='utf-8')
 assert namespace_heap_verified(text)
 assert 'RANDOM FAIL' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
 assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
 accounts=re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$',text,re.M)
 assert len(accounts)==(1 if mode=='seeded' else 3)
 assert all(a==b and live=='0' and ha==hb for a,b,live,ha,hb in accounts)
 if mode=='seeded':
  assert 'startup entropy ready=true' in text
  assert text.count('RANDOM flags/small/short/fault/fork/no-fd OK\n')==text.count('RANDOM PROBE COMPLETE\n')==1
  assert 'process family children=1 reaped=2' in text
  assert 'disk suite result: /musl/basic/random_probe: exited=0' in text
  assert text.count('unsupported syscalls count=0 first=0 last=0')==1
 else:
  assert 'startup entropy ready=false' in text
  assert text.count('RANDOM unseeded nonblock/wait/kill OK\n')==1
  assert text.count('RANDOM recovery after unseeded timeout OK\n')==1
  assert 'disk suite result: /musl/basic/a_probe: exited=0' in text
  assert 'disk suite result: /musl/basic/b_wait: timed-out' in text
  assert 'disk suite result: /musl/basic/c_after: exited=0' in text
  assert text.index('blocking request entered')<text.index('b_wait: timed-out')<text.index('recovery after unseeded timeout')
  assert text.count('unsupported syscalls count=0 first=0 last=0')==3
print('PASS: trusted seeded stream, flags/user-copy/fork/FD independence, true no-seed wait and cleanup')
