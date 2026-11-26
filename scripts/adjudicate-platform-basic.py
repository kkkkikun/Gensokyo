#!/usr/bin/env python3
"""Apply the fixed release's untouched basic checkers to recorded raw runs.

No QEMU, kernel rebuild or old observation rewrite. Upstream verdicts and
unsupported ABI observations remain separate; exit0 is never itself passed.
"""
from pathlib import Path
import hashlib
import json
import re
import subprocess
import sys
import uuid

observation=Path(sys.argv[1]).resolve()
repo=Path(sys.argv[2]).resolve()
root=Path(__file__).resolve().parents[1]
script_digest=hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
ref='4b40ee92e8b594fb20e3957ebc2f79ad43aca538'
revision=subprocess.run(['git','-c','safe.directory='+repo.as_posix(),'-C',str(repo),'rev-parse','HEAD'],capture_output=True,text=True,check=True).stdout.strip()
if revision!=ref: raise ValueError('Release checker source mismatch')
raw=json.loads(observation.read_text())
if raw['release']!='pre-20250615' or raw['integrity_problems'] or raw['raw_image_sha256_before']!=raw['raw_image_sha256_after']:
    raise ValueError('Observation provenance/integrity failure')
manifest=json.loads((root/'tests/regression/basic.json').read_text())
checker_dir=repo/'basic/user/src/oscomp'
destination=observation.parent/('adjudication-'+uuid.uuid4().hex[:8])
destination.mkdir()
rows=[]
for i,case in enumerate(raw['cases']):
    path=Path(case['path'])
    name=path.name
    flavor=path.parts[1]
    if path.parent.as_posix() == f'/{flavor}/ltp/testcases/bin' and flavor in ('musl', 'glibc'):
        continue
    log=observation.parent/case['serial_log']
    if log.parent.resolve()!=observation.parent: raise ValueError('Case log outside observation directory')
    row=dict(case)
    row.update(name=name,flavor=flavor)
    if name=='test_echo':
        row.update(status='auxiliary',upstream_passed=False)
        rows.append(row)
        continue
    if name not in manifest['cases']: raise ValueError('Unexpected release case '+name)
    text=log.read_text(errors='replace')
    alias=manifest.get('aliases',{}).get(name,name)
    start=f'========== START test_{alias} =========='
    end=f"========== END {manifest.get('end_markers',{}).get(alias,'test_'+alias)} =========="
    boundaries=text.count(start)==1 and text.count(end)==1 and text.index(start)<text.index(end)
    run=subprocess.run([sys.executable,'-B',str(root/'scripts/official-check.py'),str(log),str(checker_dir),name],capture_output=True,text=True,timeout=15)
    log_name=f'case-{i:03d}.checker.log'
    (destination/log_name).write_text(run.stdout+run.stderr)
    results=[line[len('upstream checker result: '):] for line in run.stdout.splitlines() if line.startswith('upstream checker result: ')]
    verdict=json.loads(results[0]) if len(results)==1 else None
    valid=bool(verdict and verdict.get('name')=='test_'+alias and isinstance(verdict.get('all'),int) and verdict['all']>0 and isinstance(verdict.get('results'),list))
    passed=bool(boundaries and run.returncode==0 and valid and verdict['passed']==verdict['all'])
    unknown=case['unsupported_calls']
    terminal=case['kernel_results']
    if case['observation']=='rejected': status='not_run'
    elif case['observation']=='timed_out': status='timeout'
    elif case['observation']=='faulted': status='faulted'
    elif terminal!=['exited=0'] or not passed: status='failed'
    elif len(unknown)!=1: status='error'
    elif unknown[0][0]!=0: status='unsupported'
    else: status='passed'
    row.update(status=status,upstream_verdict='accepted' if passed else 'rejected',upstream_passed=passed,upstream_result=verdict,checker_returncode=run.returncode,checker_log=log_name,markers_valid=boundaries)
    rows.append(row)
    print(flavor+'/'+name+': '+status+' upstream='+str(passed)+' unknown='+str(unknown))
groups={}
for flavor in ('musl','glibc'):
    cases=[row for row in rows if row['flavor']==flavor and row['status']!='auxiliary']
    if len(cases)!=32 or {row['name'] for row in cases}!=set(manifest['cases']): raise ValueError('Incomplete case set')
    groups[flavor]={'counts':{state:sum(row['status']==state for row in cases) for state in sorted({row['status'] for row in cases})},'upstream_full_passes':sum(row['upstream_passed'] for row in cases)}
digest=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
summary={'schema':1,'source_ref':ref,'release':'pre-20250615','input_observation_sha256':digest(observation),
         'disk_layout':raw.get('disk_layout','raw'),
         'cases':rows,'groups':groups,'checker_sha256':{p.name:digest(p) for p in checker_dir.glob('*.py')},
         'adapter_sha256':digest(root/'scripts/official-check.py'),'adjudicator_sha256':script_digest,
         'manifest_sha256':digest(root/'tests/regression/basic.json'),'platform_score_confirmed':False}
(destination/'summary.json').write_text(json.dumps(summary,indent=2)+'\n')
print('RELEASE CHECKER ADJUDICATION:',json.dumps(groups),'evidence:',destination)
raise SystemExit(int(any(row['status'] not in ('passed','auxiliary') for row in rows)))
