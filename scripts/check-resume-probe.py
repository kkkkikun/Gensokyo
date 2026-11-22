#!/usr/bin/env python3
"""Verify all captured integer slots after both kernel-mediated yields."""
from pathlib import Path
import re
import sys
text = Path(sys.argv[1]).read_text()
symbols = {name: int(address, 16) for address, _, name in (line.split() for line in Path(sys.argv[2]).read_text().splitlines() if len(line.split()) == 3)}
assert text.count('RESUME-INTEGER-SNAPSHOTS\n') == 1
payload = text.split('RESUME-INTEGER-SNAPSHOTS\n', 1)[1].splitlines()[0]
assert text.count('RESUME-PAYLOAD-START\n') == 1 and text.count('RESUME-PAYLOAD-END\n') == 1
interval = text.split('RESUME-PAYLOAD-START\n', 1)[1].split('RESUME-PAYLOAD-END\n', 1)[0]
assert interval == 'RESUME-INTEGER-SNAPSHOTS\n' + payload + '\n', 'kernel transition output polluted user payload'
assert len(payload) == 1024 and re.fullmatch('[0-9a-f]+', payload)
values = [int(payload[i:i+16], 16) for i in range(0, len(payload), 16)]
for round_index, base in enumerate((0x100, 0x200)):
    expected = [base + i for i in range(32)]
    expected[0] = expected[2] = expected[10] = 0  # x0, SP=0, yield return.
    expected[17] = 124
    expected[31] = symbols['snapshot_one' if round_index == 0 else 'snapshot_two']
    assert values[round_index*32:(round_index+1)*32] == expected, (round_index, values)
# Two yields and four actual writes now return through the owned file-event
# boundary. The captured GPR values/PC and exact payload remain unchanged.
assert 'Gensokyo: user elf: context resumptions: 6' in text
loop_start = text.index('Gensokyo: disk suite begin: /musl/basic/yield_loop')
probe_start = text.index('Gensokyo: disk suite begin: /musl/basic/resume_probe')
assert loop_start < probe_start
loop = text[loop_start:probe_start]
handoffs = re.findall(r'context resumptions: (\d+)', loop)
assert len(handoffs) == 1 and int(handoffs[0]) > 2
assert 'disk suite result: /musl/basic/yield_loop: timed-out' in loop
assert loop.count('watchdog armed:') == 1 and loop.count('watchdog disarmed: sie-after=0') == 1
armed = re.findall(r'watchdog armed: deadline=(\d+)', loop)
expired = re.findall(r'result: /musl/basic/yield_loop: timed-out deadline=(\d+) observed=(\d+)', loop)
assert len(armed) == len(expired) == 1
assert expired[0][0] == armed[0] and int(expired[0][1]) >= int(armed[0])
assert 'Gensokyo: disk suite result: /musl/basic/resume_probe: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
assert 'Gensokyo: watchdog disarmed: sie-after=0' in text
accounts = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', text, re.M)
assert len(accounts) == 2
for before, after, live, heap_before, heap_after in accounts:
    assert before == after and live == '0' and heap_before == heap_after
assert 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'Gensokyo: shutdown' in text
print('PASS: repeated-yield budget cannot reset, then 64 integer slots/SP0 and resource reclamation')
