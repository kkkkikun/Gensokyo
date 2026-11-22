#!/usr/bin/env python3
from pathlib import Path
import re
import sys
text = Path(sys.argv[1]).read_text()
for label in ('fork/dup share offsets; independent opens and local cwd/close', 'path types, seek, EOF and error rollback', 'high descriptor output', 'capacity/reuse and invalid targets'):
    assert text.count('FD ' + label + ' OK\n') == 1, label
assert text.count('FD PROBE COMPLETE\n') == 1
assert 'FD FAIL' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'disk suite result: /musl/basic/fd_probe: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
assert 'process family children=1 reaped=2' in text
accounts = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', text, re.M)
assert len(accounts) == 1
before, after, live, heap_before, heap_after = accounts[0]
assert before == after and live == '0' and heap_before == heap_after
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
print('PASS: real disk reads, fork/dup shared offsets, local close/cwd, pathname validation, seek/EOF, error rollback and fd capacity/reuse')
