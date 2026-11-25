#!/usr/bin/env python3
"""Judge the boot protocol and each actual group independently."""
import argparse
from pathlib import Path
import re
import subprocess
import sys

parser = argparse.ArgumentParser()
parser.add_argument("--arch", choices=("riscv64", "loongarch64"), default="riscv64")
parser.add_argument("log")
parser.add_argument("checkers")
parser.add_argument("programs", nargs="+")
args = parser.parse_args()

arch = args.arch
log, checkers, programs = args.log, args.checkers, args.programs
disarm_field = "sie-after=0" if arch == "riscv64" else "ecfg-after=0"
text = Path(log).read_text()
assert '-initrd' not in text and text.count('QEMU command:') == 1
assert 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'disk suite begin: /ignored-spin' not in text
assert 'Gensokyo: boot plan finished: groups-run=2' in text
assert f'Gensokyo: boot ok (arch={arch})' in text and 'Gensokyo: shutdown' in text
last = -1
for flavor in ('musl', 'glibc'):
    label = 'basic-' + flavor
    start = '#### OS COMP TEST GROUP START ' + label + ' ####'
    end = '#### OS COMP TEST GROUP END ' + label + ' ####'
    assert text.count(start) == 1 and text.count(end) == 1
    begin, finish = text.index(start), text.index(end)
    assert last < begin < finish
    last = finish
    segment = text[begin:finish]
    expected = ['/' + flavor + '/basic/' + name for name in programs]
    if flavor == 'musl': expected.insert(0, '/musl/basic/rejected')
    assert re.findall(r'^Gensokyo: disk suite begin: (.+)$', segment, re.M) == expected
    accounts = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', segment, re.M)
    assert len(accounts) == len(expected)
    for before, after, live, heap_before, heap_after in accounts:
        assert before == after and live == '0' and heap_before == heap_after
    assert segment.count(f'watchdog disarmed: {disarm_field}') == len(programs)
    assert segment.count('unsupported syscalls count=0 first=0 last=0') == len(programs)
    segment_path = Path(log).with_name(label + '.serial.log')
    with segment_path.open('x') as output: output.write(segment)
    for name in programs:
        assert 'disk suite result: /%s/basic/%s: exited=0' % (flavor, name) in segment
        assert segment.count('========== START test_%s ==========' % name) == 1
        assert segment.count('========== END test_%s ==========' % name) == 1
        subprocess.run([sys.executable, 'scripts/official-check.py', str(segment_path), checkers, name], check=True)
identities = re.findall(r'the program runs as pid=(\d+) parent=(\d+)', text)
expected_count = 2 * len(programs)
assert len(identities) == expected_count and len({p for p, _ in identities}) == expected_count
parents = {parent for _, parent in identities}
assert len(parents) == 1 and '0' not in parents
assert not parents.intersection({p for p, _ in identities})
print(f'PASS ({arch}): two ordered groups, independent upstream checkers, persistent PID ownership, accounting and selection')
