#!/usr/bin/env python3
"""Keep kernel outcomes, upstream verdicts and unsupported calls separate."""
from pathlib import Path
from resource_accounting import namespace_heap_verified
import json
import hashlib
import re
import subprocess
import sys

log, checker_dir = map(Path, sys.argv[1:])
manifest = json.loads(Path('tests/regression/basic.json').read_text())
text = log.read_text()
namespace_heap_ok = namespace_heap_verified(text)
assert text.count('QEMU command:') == 1 and '-initrd' not in text
assert 'Gensokyo: PANIC:' not in text and 'Gensokyo: TRAP ' not in text
assert 'Gensokyo: boot plan finished: groups-run=1' in text
assert 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text
begin = '#### OS COMP TEST GROUP START basic-musl ####'
end = '#### OS COMP TEST GROUP END basic-musl ####'
assert text.count(begin) == 1 and text.count(end) == 1
group = text.split(begin, 1)[1].split(end, 1)[0]
entries = list(re.finditer(r'^Gensokyo: disk suite begin: /musl/basic/([a-z0-9_]+)$', group, re.M))
expected = manifest['cases'] + ['test_echo']
observed = [entry[1] for entry in entries]
assert len(set(observed)) == len(observed) and set(observed) <= set(expected)
assert observed == [name for name in expected if name in observed]
rows = []
for index, entry in enumerate(entries):
    name = entry[1]
    segment = group[entry.start():entries[index+1].start() if index+1 < len(entries) else len(group)]
    segment_path = log.with_name(name + '.serial.log')
    with segment_path.open('x') as output: output.write(segment)
    result = re.findall(r'^Gensokyo: disk suite result: /musl/basic/' + re.escape(name) + r': (.+)$', segment, re.M)
    assert len(result) == 1
    accounts = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', segment, re.M)
    assert len(accounts) == 1
    before, after, live, heap_before, heap_after = accounts[0]
    assert before == after and live == '0' and (heap_before == heap_after or namespace_heap_ok)
    audit = re.findall(r'unsupported syscalls count=(\d+) first=(\d+) last=(\d+)', segment)
    row = {'heap_scope': 'namespace' if namespace_heap_ok else 'program', 'name': name, 'kernel_result': result[0], 'serial_log': segment_path.name,
           'unsupported_calls': dict(zip(('count','first','last'), map(int, audit[0]))) if audit else None}
    if name == 'test_echo':
        row.update(status='auxiliary', upstream_result=None)
        rows.append(row)
        continue
    checked = subprocess.run([sys.executable, 'scripts/official-check.py', str(segment_path), str(checker_dir), name], capture_output=True, text=True, timeout=15)
    with log.with_name(name + '.checker.log').open('x') as output:
        output.write(checked.stdout + checked.stderr)
    verdicts = [line.removeprefix('upstream checker result: ') for line in checked.stdout.splitlines() if line.startswith('upstream checker result: ')]
    verdict = json.loads(verdicts[0]) if len(verdicts) == 1 else None
    row['checker_returncode'] = checked.returncode
    row['checker_log'] = name + '.checker.log'
    row['upstream_result'] = verdict
    oracle_passed = checked.returncode == 0 and verdict is not None and verdict['all'] > 0 and verdict['passed'] == verdict['all']
    row['upstream_passed'] = oracle_passed
    kernel = result[0]
    if kernel.startswith('rejected='): status = 'not_run'
    elif kernel.startswith('timed-out'): status = 'timeout'
    elif kernel.startswith('Faulted('): status = 'faulted'
    elif kernel != 'exited=0': status = 'failed'
    elif not oracle_passed: status = 'failed'
    elif not audit: status = 'error'
    elif int(audit[0][0]) != 0: status = 'unsupported'
    else: status = 'passed'
    row['status'] = status
    rows.append(row)
    print(name + ': ' + status + ' kernel=' + kernel + ' unsupported=' + str(row['unsupported_calls']))
by_name = {row['name']: row for row in rows}
for name in manifest['cases']:
    if name not in by_name:
        by_name[name] = {'name': name, 'status': 'not_run', 'reason': 'not_discovered', 'kernel_result': None,
                         'upstream_result': None, 'upstream_passed': False, 'unsupported_calls': None}
cases = [by_name[name] for name in manifest['cases']]
summary = {'schema': 1, 'suite': 'basic', 'arch': 'riscv64', 'adapter': 'configured-disk',
           'source_ref': manifest['source_ref'], 'build_adaptation': '-static -no-pie -Wl,--build-id=none',
           'cases': cases, 'auxiliary': [row for row in rows if row['status'] == 'auxiliary'],
           'analysis_adapter_sha256': hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
           'official_adapter_sha256': hashlib.sha256(Path('scripts/official-check.py').read_bytes()).hexdigest(),
           'manifest_sha256': hashlib.sha256(Path('tests/regression/basic.json').read_bytes()).hexdigest(),
           'counts': {state: sum(row['status'] == state for row in cases) for state in sorted({row['status'] for row in cases})},
           'upstream_full_passes': sum(row.get('upstream_passed', False) for row in cases)}
with log.with_name('summary.json').open('x') as output: json.dump(summary, output, indent=2)
print('BASIC BASELINE:', json.dumps(summary['counts']), 'upstream full passes=', summary['upstream_full_passes'])
# A collected baseline can contain failures. It is not an acceptance gate.
# Return nonzero when any official case is incomplete; remote.sh still fetches.
sys.exit(int(any(row['status'] != 'passed' for row in cases)))
