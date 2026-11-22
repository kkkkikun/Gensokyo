#!/usr/bin/env python3
from pathlib import Path
import re
import sys
text = Path(sys.argv[1]).read_text()
for label in ('isolation, lineage, heap and wait error semantics', 'child fault isolated and reaped', 'zombie capacity and reuse', 'orphan continued without fabricated parent'):
    assert text.count('PROCESS ' + label + ' OK') == 1, label
assert text.count('PROCESS PROBE COMPLETE') == 1
assert 'PROCESS FAIL:' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'disk suite result: /musl/basic/process_probe: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
family = re.findall(r'process family children=(\d+) reaped=(\d+)', text)
assert len(family) == 2 and family[0] == ('1', '2')
assert int(family[1][0]) == 69 and int(family[1][1]) == 70
loop_start = text.index('Gensokyo: disk suite begin: /musl/basic/process_loop')
probe_start = text.index('Gensokyo: disk suite begin: /musl/basic/process_probe')
assert loop_start < probe_start
loop = text[loop_start:probe_start]
assert loop.count('PROCESS-ORPHAN-VERIFIED\n') == 1
assert 'disk suite result: /musl/basic/process_loop: timed-out' in loop
assert loop.count('watchdog armed:') == loop.count('watchdog disarmed: sie-after=0') == 1
armed = re.findall(r'watchdog armed: deadline=(\d+)', loop)
expired = re.findall(r'result: /musl/basic/process_loop: timed-out deadline=(\d+) observed=(\d+)', loop)
assert len(armed) == len(expired) == 1 and armed[0] == expired[0][0]
assert int(expired[0][1]) >= int(armed[0])
accounts = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', text, re.M)
assert len(accounts) == 2
for before, after, live, heap_before, heap_after in accounts:
    assert before == after and live == '0' and heap_before == heap_after
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
print('PASS: whole-family timeout/recovery, independent memory, lineage, child faults, wait error consumption, zombie limits/reuse and orphan cleanup')
