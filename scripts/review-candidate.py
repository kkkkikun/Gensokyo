#!/usr/bin/env python3
"""Write a review manifest without modifying the index, history or worktree.

List actual Git-visible inputs, reject unexpected roots and build/private
artifacts, and compare a previously tested filtered delivery manifest.
The output is ignored evidence, never an assertion that a commit exists.
"""
from pathlib import Path
import hashlib
import json
import subprocess
import sys
import tomllib
import uuid

ROOT = Path(__file__).resolve().parents[1]


def git(*args):
    return subprocess.run(['git', '-C', str(ROOT), *args], capture_output=True,
                          check=True).stdout


def main():
    if len(sys.argv) != 2:
        raise SystemExit('Usage: review-candidate.py FILTERED_SOURCE_MANIFEST')
    prior = json.loads(Path(sys.argv[1]).read_text(encoding='utf-8'))
    if git('diff', '--cached', '--name-only').strip():
        raise SystemExit('Index is not empty: review its existing content first')
    roots = {'kernel', 'scripts', 'config', 'docs', 'tests', 'vendor'}
    files = {'.gitattributes', '.gitignore', 'AGENTS.md', 'Cargo.toml',
             'Cargo.lock', 'Makefile', 'README.md', 'rust-toolchain.toml'}
    names = sorted(set(git('ls-files', '--cached', '--others',
                           '--exclude-standard', '-z').decode().rstrip('\0').split('\0')))
    records = {}
    for name in names:
        relative = Path(name)
        if name not in files and relative.parts[0] not in roots:
            raise ValueError('Unexpected candidate root: ' + name)
        if (name == 'config/remote.env' or '__pycache__' in relative.parts or
            relative.suffix in {'.pyc', '.img', '.xz', '.gz', '.o', '.a', '.rlib', '.so', '.exe'}):
            raise ValueError('Private/generated input: ' + name)
        path = ROOT / relative
        if path.is_symlink() or not path.is_file():
            raise ValueError('Missing input or symlink: ' + name)
        data = path.read_bytes()
        if data.startswith((b'\x7fELF', b'MZ', b'-----BEGIN OPENSSH PRIVATE KEY-----')):
            raise ValueError('Executable or private key input: ' + name)
        records[name] = hashlib.sha256(data).hexdigest()
    missing = sorted(set(prior) - set(records))
    # Documentation and verification scripts may advance after the kernel
    # was built; report those separately instead of mislabelling all sources
    # as exactly the already-tested version.
    changed = sorted(p for p, digest in prior.items() if records.get(p) != digest)
    implementation_changed = [p for p in changed if p.startswith(('kernel/', 'vendor/', 'config/'))
                              or p in {'Makefile', 'Cargo.toml', 'Cargo.lock'}]
    comment_only = []
    # These two reviewed build descriptions had obsolete default-feature
    # comments. Compare the actual tested file, not a claimed old digest.
    tested_tree = Path(sys.argv[1]).parent / 'source'
    for name in implementation_changed:
        if name == 'kernel/Cargo.toml':
            same = (tomllib.loads((ROOT / name).read_text(encoding='utf-8')) ==
                    tomllib.loads((tested_tree / name).read_text(encoding='utf-8')))
        elif name == 'Makefile':
            def commands(path):
                return [line for line in path.read_text(encoding='utf-8').splitlines()
                        if not line.lstrip().startswith('#')]
            same = commands(ROOT / name) == commands(tested_tree / name)
        else:
            same = False
        if same:
            comment_only.append(name)
    implementation_changed = [p for p in implementation_changed if p not in comment_only]
    if missing or implementation_changed:
        raise ValueError({'missing_delivery_inputs': missing,
                          'changed_kernel_build_inputs': implementation_changed})
    result = {'schema': 1, 'base_commit': git('rev-parse', 'HEAD').decode().strip(),
              'dirty': bool(git('status', '--porcelain')),
              'index_empty': True, 'git_or_platform_submission': False,
              'tested_delivery_manifest_sha256': hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest(),
              'later_documentation_or_verification_changes': changed,
              'comment_only_build_changes': comment_only,
              'files': records}
    destination = ROOT / 'logs' / ('candidate-review.' + uuid.uuid4().hex[:8])
    destination.mkdir()
    (destination / 'manifest.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    (destination / 'files.txt').write_text('\n'.join(names) + '\n', encoding='utf-8')
    print('Candidate inputs:', len(records), 'later documentation/verification:', len(changed))
    print('Review evidence:', destination)
    print('Manifest SHA256:', hashlib.sha256((destination / 'manifest.json').read_bytes()).hexdigest())


if __name__ == '__main__':
    main()
