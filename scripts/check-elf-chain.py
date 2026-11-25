#!/usr/bin/env python3
from pathlib import Path
import re
import sys
text=Path(sys.argv[1]).read_text()
assert text.count('CHAIN INTERPRETER ENTERED\n')==text.count('CHAIN MAIN REACHED\n')==1
assert text.index('CHAIN INTERPRETER ENTERED\n')<text.index('CHAIN MAIN REACHED\n')
assert text.count('CHAIN IOV-PREFIX\n')==1
assert 'CHAIN STARTUP FAIL' not in text and 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'disk suite result: /musl/basic/missing_interp: rejected=interpreter path lookup failed' in text
assert 'interpreter ELF refused: SegmentOutOfFile' in text
assert 'disk suite result: /musl/basic/truncated_interp: rejected=invalid interpreter ELF' in text
assert 'disk suite result: /musl/basic/chain_main: exited=0' in text
assert 'unsupported syscalls count=0 first=0 last=0' in text
entries=re.findall(r'main-entry=(0x[0-9a-f]+) main-bias=(0x[0-9a-f]+) interpreter-base=(0x[0-9a-f]+) initial-entry=(0x[0-9a-f]+)',text)
assert len(entries)==1
main,bias,base,initial=map(lambda value:int(value,16),entries[0])
assert bias>0 and base>0 and main!=initial and initial>=base
accounts=re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$',text,re.M)
assert len(accounts)==3
for before,after,live,ha,hb in accounts: assert before==after and live=='0' and ha==hb
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
print('PASS: PIE interpreter with a 2 MiB file, auxiliary vector, transfer to main, missing/truncated rejection and cleanup')
