#!/usr/bin/env python3
"""Read user-exported platform serial logs without inventing build provenance.

The optional pinned baseline checkers compare output only. Their acceptance
is not the platform score; the kernel/image hashes and host exit code are
unknown unless supplied by a separate platform artifact.
"""
from pathlib import Path
import argparse
import hashlib
import json
import re
import subprocess
import sys
import uuid
try:
    from resource_accounting import namespace_heap_verified
except ModuleNotFoundError:  # Also permit import as a module from project root.
    from scripts.resource_accounting import namespace_heap_verified


def inspect(text):
    namespace = "Gensokyo: root namespace active:" in text
    namespace_error = None
    try:
        namespace_ok = namespace_heap_verified(text)
    except AssertionError as error:
        namespace_ok = False
        namespace_error = str(error)
    starts = list(re.finditer(r'^Gensokyo: disk suite begin: (.+)$', text, re.M))
    rows = []
    for i, start in enumerate(starts):
        payload = text[start.start():starts[i + 1].start() if i + 1 < len(starts) else len(text)]
        terminal = re.findall(r'^Gensokyo: disk suite result: ' + re.escape(start[1]) + r': (.+)$', payload, re.M)
        unknown = re.findall(r'unsupported syscalls count=(\d+) first=(\d+) last=(\d+)', payload)
        account = re.findall(r'frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$', payload, re.M)
        balanced = len(account) == 1 and account[0][0] == account[0][1] and account[0][2] == '0' and (namespace_ok if namespace else account[0][3] == account[0][4])
        state = 'incomplete'
        if len(terminal) == 1:
            value = terminal[0]
            state = ('exited_zero_unjudged' if value == 'exited=0' else 'faulted' if value.startswith('Faulted(')
                     else 'signaled' if value.startswith('Signaled(') else 'timed_out' if value.startswith('timed-out') else 'rejected' if value.startswith('rejected=') else 'failed_exit')
        rows.append({'path': start[1], 'observation': state, 'kernel_results': terminal,
                     'unsupported_calls': [list(map(int, x)) for x in unknown],
                     'balanced_resources': balanced, 'heap_scope': 'namespace' if namespace else 'program', 'payload': payload})
    groups = re.findall(r'^#### OS COMP TEST GROUP START (.+) ####$', text, re.M)
    protocol = all(text.count(f'#### OS COMP TEST GROUP START {g} ####') == 1 and
                   text.count(f'#### OS COMP TEST GROUP END {g} ####') == 1 and
                   text.index(f'#### OS COMP TEST GROUP START {g} ####') < text.index(f'#### OS COMP TEST GROUP END {g} ####') for g in groups)
    return {'reported_qemu_command': text.splitlines()[0] if text else None,
            'namespace_heap_verified': namespace_ok, 'namespace_heap_error': namespace_error,
            'groups': groups, 'group_boundaries_complete': protocol,
            'kernel_boot_complete': 'Gensokyo: boot ok' in text and 'Gensokyo: shutdown' in text,
            'kernel_fatal': 'Gensokyo: PANIC:' in text or 'Gensokyo: TRAP ' in text,
            'explicit_not_run': re.findall(r'^Gensokyo: boot plan not run: (.+)$', text, re.M), 'cases': rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('logs', nargs='+', type=Path)
    parser.add_argument('--checker-source', type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    output = root / 'logs' / ('submission-analysis.' + uuid.uuid4().hex[:8])
    output.mkdir()
    manifest = json.loads((root / 'tests/regression/basic.json').read_text(encoding='utf-8'))
    revision = None
    if args.checker_source:
        repo = args.checker_source.resolve()
        revision = subprocess.run(['git', '-c', 'safe.directory=' + repo.as_posix(), '-C', str(repo), 'rev-parse', 'HEAD'], capture_output=True, text=True, check=True).stdout.strip()
        if revision != '4b40ee92e8b594fb20e3957ebc2f79ad43aca538':
            raise ValueError('Baseline checker revision differs')
    summaries = []
    for log_i, log in enumerate(args.logs):
        raw = log.read_bytes()
        report = inspect(raw.decode('utf-8-sig').replace('\r\n', '\n'))
        report.update(source_file=log.name, source_sha256=hashlib.sha256(raw).hexdigest(),
                      artifact_kind='user-exported platform transcript', kernel_elf_sha256=None,
                      test_image_sha256=None, host_qemu_exit_status=None, platform_score=None,
                      comparison_checker_ref=revision)
        for case_i, row in enumerate(report['cases']):
            serial = output / f'log-{log_i}-case-{case_i:03d}.serial.log'
            serial.write_text(row.pop('payload'), encoding='utf-8')
            row['serial_log'] = serial.name
            name = Path(row['path']).name
            row['baseline_checker_accepted'] = None
            if revision and name in manifest['cases']:
                run = subprocess.run([sys.executable, '-B', str(root / 'scripts/official-check.py'), str(serial), str(repo / 'basic/user/src/oscomp'), name], capture_output=True, text=True, timeout=15)
                checker_log = serial.with_suffix('.checker.log')
                checker_log.write_text(run.stdout + run.stderr, encoding='utf-8')
                alias = manifest.get('aliases', {}).get(name, name)
                begin = f'========== START test_{alias} =========='
                end = f"========== END {manifest.get('end_markers', {}).get(alias, 'test_' + alias)} =========="
                payload = serial.read_text(encoding='utf-8')
                boundaries = payload.count(begin) == payload.count(end) == 1 and payload.index(begin) < payload.index(end)
                results = [line.removeprefix('upstream checker result: ') for line in run.stdout.splitlines() if line.startswith('upstream checker result: ')]
                verdict = json.loads(results[0]) if len(results) == 1 else None
                accepted = bool(boundaries and run.returncode == 0 and verdict and verdict.get('name') == 'test_' + alias and verdict.get('all', 0) > 0 and verdict.get('passed') == verdict['all'])
                row.update(baseline_checker_accepted=accepted, baseline_checker_result=verdict, checker_log=checker_log.name)
                row['baseline_supported_acceptance'] = bool(accepted and row['kernel_results'] == ['exited=0'] and row['unsupported_calls'] == [[0, 0, 0]] and row['balanced_resources'])
        report['counts'] = {s: sum(x['observation'] == s for x in report['cases']) for s in sorted({x['observation'] for x in report['cases']})}
        report['baseline_supported_by_group'] = {g: sum(x.get('baseline_supported_acceptance', False) for x in report['cases'] if x['path'].startswith('/' + g + '/basic/')) for g in ('musl', 'glibc')}
        summaries.append(report)
        print(log.name, 'cases=', len(report['cases']), 'observations=', report['counts'], 'baseline comparisons=', report['baseline_supported_by_group'], 'not-run=', report['explicit_not_run'])
    (output / 'summary.json').write_text(json.dumps(summaries, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print('External transcript analysis:', output)


if __name__ == '__main__':
    main()
