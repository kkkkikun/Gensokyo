#!/usr/bin/env python3
"""Restore exact crate metadata removed by hidden-file submission filtering.

The non-hidden checksum files are original manifests, not weakened file
lists. Registered hidden input bytes are backed up under their content hash
in config/vendor-hidden/<crate>/. Nothing is fetched or synthesized. Cargo
then verifies the complete original file list and package checksum itself.
"""
import hashlib
import json
from pathlib import Path, PurePosixPath


def restore(root):
    vendor = root / "vendor"
    backups = root / "config/vendor-hidden"
    manifests = sorted(vendor.glob("*/cargo-checksum.json"))
    if not manifests:
        raise ValueError("missing non-hidden vendor checksum manifests")
    restored = 0
    for manifest in manifests:
        crate = manifest.parent
        if any(p.is_symlink() for p in (manifest, *manifest.parents)):
            raise ValueError("symlinked vendor metadata: " + str(crate))
        raw = manifest.read_bytes()
        records = json.loads(raw)
        for name, expected in records["files"].items():
            path = PurePosixPath(name)
            if path.is_absolute() or ".." in path.parts or "\\" in name or path.as_posix() != name:
                raise ValueError("invalid vendor input path: " + name)
            if not any(part.startswith(".") for part in path.parts):
                continue
            if len(expected) != 64 or any(c not in "0123456789abcdef" for c in expected):
                raise ValueError("invalid vendor checksum")
            target = crate / name
            # Refuse symlinked components before reading or writing; no backup
            # or destination may redirect restoration outside these trees.
            if any(p.is_symlink() for p in (target, *target.parents)):
                raise ValueError("symlinked vendor input: " + name)
            if target.exists():
                if hashlib.sha256(target.read_bytes()).hexdigest() != expected:
                    raise ValueError("conflicting original vendor input: " + name)
                continue
            backup = backups / crate.name / expected
            if any(p.is_symlink() for p in (backup, *backup.parents)):
                raise ValueError("symlinked vendor backup")
            data = backup.read_bytes()
            if hashlib.sha256(data).hexdigest() != expected:
                raise ValueError("damaged vendor backup: " + name)
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as output:
                output.write(data)
            restored += 1
        hidden = crate / ".cargo-checksum.json"
        if hidden.is_symlink():
            raise ValueError("symlinked vendor checksum manifest")
        if hidden.exists():
            if hidden.read_bytes() != raw:
                raise ValueError("conflicting vendor checksum manifests: " + crate.name)
        else:
            with hidden.open("xb") as output:
                output.write(raw)
            restored += 1
    return restored


if __name__ == "__main__":
    print("Restored vendor inputs:", restore(Path(__file__).resolve().parents[1]))
