#!/usr/bin/env python3
from pathlib import Path
import re
import struct
import sys
text = Path(sys.argv[1]).read_text()
stat = Path(sys.argv[2]).read_text()
for label in ('real metadata, sparse sectors, signed times, statat and errors', 'directory wire, shared cookies, fork, rewind and error rollback'):
    assert text.count('META '+label+' OK\n') == 1, label
assert text.count('META PROBE COMPLETE\n') == 1
assert 'META FAIL' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
payload = re.findall(r'^META-STAT-HEX ([0-9a-f]{256})$', text, re.M)
assert len(payload) == 1
wire = bytes.fromhex(payload[0])
word = lambda offset: struct.unpack_from('<Q', wire, offset)[0]
integer = lambda offset: struct.unpack_from('<I', wire, offset)[0]
signed = lambda offset: struct.unpack_from('<q', wire, offset)[0]
assert word(8) == int(re.search(r'Inode:\s+(\d+)', stat)[1])
assert integer(16) == 0o100640 and integer(20) == 3
assert integer(24) == 65537 and integer(28) == 131074
assert word(48) == 12288 and integer(56) == 4096 and word(64) == 16
assert signed(72) == 2147483649 and word(80) == 444444444
assert signed(88) == -1 and word(96) == 0
assert signed(104) == 2147483647 and word(112) == 999999999
assert all(b == 0 for part in (wire[40:48],wire[60:64],wire[120:128]) for b in part)
assert re.search(r'User:\s+65537\s+Group:\s+131074', stat)
assert re.search(r'Links:\s+3\s+Blockcount:\s+16', stat)
assert 'disk suite result: /musl/basic/metadata_probe: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
assert 'process family children=1 reaped=2' in text
accounts = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', text, re.M)
assert len(accounts) == 1
before,after,live,heap_before,heap_after=accounts[0]
assert before==after and live=='0' and heap_before==heap_after
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
print('PASS: real ext4 metadata against debugfs, sparse sectors, complete stat wire, dirent cookies/ownership and rollback')
