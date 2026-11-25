#!/usr/bin/env python3
"""Keep raw official execution observations separate from upstream verdicts.

The release binary provenance is known; its matching checker revision must
be established separately. Exited-zero-unjudged is deliberately not passed.
"""
from pathlib import Path
from resource_accounting import namespace_heap_verified
import hashlib
import json
import re
import sys

directory=Path(sys.argv[1])
qemu_status=int(sys.argv[2])
before,after=sys.argv[3:5]
arch=sys.argv[5] if len(sys.argv)>5 else 'riscv64'
layout=sys.argv[7] if len(sys.argv)>7 else 'raw'
asset_id,asset_sha256={
    'riscv64':(264113517,'2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087'),
    'loongarch64':(264111425,'3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b'),
}[arch]
if len(sys.argv)>6 and sys.argv[6]!=asset_sha256:
    raise ValueError('Probe and report release digests disagree')
text=(directory/'serial.log').read_text(errors='replace')
namespace_heap_ok=namespace_heap_verified(text)
starts=list(re.finditer(r'^Gensokyo: disk suite begin: (.+)$',text,re.M))
rows=[]
problems=[]
for index,start in enumerate(starts):
    end=starts[index+1].start() if index+1<len(starts) else len(text)
    payload=text[start.start():end]
    case_log=f'case-{index:03d}.serial.log'
    (directory/case_log).write_text(payload)
    path=start[1]
    terminal=re.findall(r'^Gensokyo: disk suite result: '+re.escape(path)+r': (.+)$',payload,re.M)
    audit=re.findall(r'unsupported syscalls count=(\d+) first=(\d+) last=(\d+)',payload)
    accounts=re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$',payload,re.M)
    state='incomplete'
    if len(terminal)==1:
        reason=terminal[0]
        state=('exited_zero_unjudged' if reason=='exited=0' else
               'rejected' if reason.startswith('rejected=') else
               'timed_out' if reason.startswith('timed-out') else
               'faulted' if reason.startswith('Faulted(') else 'signaled' if reason.startswith('Signaled(') else 'failed_exit')
    balanced=False
    if len(accounts)==1:
        a,b,live,heap_a,heap_b=accounts[0]
        balanced=a==b and live=='0' and (heap_a==heap_b or namespace_heap_ok)
    if not balanced: problems.append(path+': missing/unbalanced accounting')
    if state=='incomplete': problems.append(path+': missing terminal result')
    if state not in ('rejected','incomplete') and len(audit)!=1:
        problems.append(path+': missing syscall audit')
    rows.append({'path':path,'observation':state,'kernel_results':terminal,
                 'unsupported_calls': [list(map(int, item)) for item in audit],
                 'balanced_resources':balanced,'heap_scope':'namespace' if namespace_heap_ok else 'program','serial_log':case_log,
                 'upstream_verdict':'not_run'})
if qemu_status!=0: problems.append(f'QEMU status={qemu_status}')
if before!=after: problems.append('original image changed')
if 'Gensokyo: PANIC:' in text or 'Gensokyo: TRAP ' in text: problems.append('fatal kernel diagnostic')
if f'Gensokyo: boot ok (arch={arch})' not in text or 'Gensokyo: shutdown' not in text:
    problems.append('boot/shutdown incomplete')
if not rows: problems.append('no ELF attempt reached the suite')
groups=re.findall(r'^#### OS COMP TEST GROUP START (.+) ####$',text,re.M)
for group in groups:
    if text.count(f'#### OS COMP TEST GROUP START {group} ####')!=1 or text.count(f'#### OS COMP TEST GROUP END {group} ####')!=1:
        problems.append('incomplete/duplicate group '+group)
counts={state:sum(row['observation']==state for row in rows) for state in sorted({row['observation'] for row in rows})}
result={'schema':1,'release':'pre-20250615','arch':arch,'asset_id':asset_id,'disk_layout':layout,
        'asset_sha256':asset_sha256,
        'raw_image_sha256_before':before,'raw_image_sha256_after':after,'qemu_status':qemu_status,
        'groups_observed':groups,'cases':rows,'observation_counts':counts,
        'integrity_problems':problems,'upstream_verdicts_applied':False,
        'serial_sha256':hashlib.sha256((directory/'serial.log').read_bytes()).hexdigest()}
if layout=='vfat-fixture':
    result['embedded_release_ext4_sha256']=(directory/'embedded-root.sha256').read_text().strip()
(directory/'summary.json').write_text(json.dumps(result,indent=2)+'\n')
print('OFFICIAL IMAGE OBSERVATIONS:',json.dumps(counts),'integrity problems:',json.dumps(problems))
raise SystemExit(bool(problems))
