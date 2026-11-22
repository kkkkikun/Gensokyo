#!/usr/bin/env python3
"""Validate real arena/frame accounting; OOM uses the actual allocation hook."""
import json
import re
import sys
from pathlib import Path

arch, log_path = sys.argv[1:3]
oom = len(sys.argv) == 4 and sys.argv[3] == "oom"
text = Path(log_path).read_text()
assert f"Gensokyo: entered Rust (arch={arch})" in text
assert "Gensokyo: owned-frame checks passed (simultaneous handles, aligned run, Drop recycle)" in text
ready = re.search(r"Gensokyo: heap ready start=(0x[0-9a-f]+) bytes=(\d+) frames=(\d+) free-before-heap=(\d+) free-after-heap=(\d+)", text)
assert ready, "heap initialization missing"
start, size, frames, before, after = [int(ready[1], 16)] + [int(v) for v in ready.groups()[1:]]
assert start % 4096 == 0 and size == 2 * 1024 * 1024 and frames * 4096 == size
assert before - after == frames
paging = re.search(r"page-table-frames=(\d+) free-after-paging=(\d+)", text)
assert paging and int(paging[2]) == before
usable = [(int(a, 16), int(b, 16)) for a, b in re.findall(r"USABLE (0x[0-9a-f]+)\.\.(0x[0-9a-f]+)", text)]
assert any(a <= start and start + size <= b for a, b in usable), "arena crosses unmanaged memory"
assert f"Gensokyo: heap checks passed (Box, Vec, alignment, zeroing, OOM, coalescing) free={size} live=0 largest={size}" in text
if oom:
    assert "Gensokyo: heap probe kind=oom" in text
    assert f"kernel allocation failed: size={size * 2} align=1" in text
    assert text.count("Gensokyo: PANIC:") == 1
    assert "Gensokyo: TRAP " not in text and "Gensokyo: boot ok" not in text
    assert "heap OOM probe unexpectedly returned" not in text
Path(log_path).with_suffix(".heap.json").write_text(json.dumps({"arch": arch, "arena": hex(start), "bytes": size, "frames": frames, "oom_hook": oom}, indent=2) + "\n")
print(f"PASS: {arch}/heap: contiguous backing, owned frames, object recycle" + (", real OOM hook" if oom else ""))
