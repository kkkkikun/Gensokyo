#!/usr/bin/env python3
"""Independently check guest RAM/reservations/frame counts from a boot report."""

import json
import re
import sys
from pathlib import Path

arch, memory, log_path, *initrd_size = sys.argv[1:]
text = Path(log_path).read_text()
scale = {"M": 1024**2, "G": 1024**3}
expected_bytes = int(memory[:-1]) * scale[memory[-1]]
page = 4096


def ranges(label):
    return [(int(start, 16), int(end, 16)) for start, end in re.findall(
        rf"^  {label} (0x[0-9a-f]+)\.\.(0x[0-9a-f]+)$", text, re.M
    )]


ram, reserved, usable = (ranges(label) for label in ("RAM", "RESERVED", "USABLE"))
metadata, dtb = ranges("METADATA"), ranges("DTB")
initrd = ranges("INITRD")
if initrd_size:
    assert len(initrd) == 1 and initrd[0][1] - initrd[0][0] == int(initrd_size[0])
assert ram and reserved and usable and len(metadata) == len(dtb) == 1
assert all(start < end for start, end in ram + reserved + usable + metadata + dtb)
assert all(left[1] < right[0] for left, right in zip(ram, ram[1:]))
assert sum(end - start for start, end in ram) == expected_bytes, "wrong discovered RAM size"
if arch == "loongarch64":
    assert ram == [(0, 0x10000000), (0x80000000, 0x80000000 + expected_bytes - 0x10000000)]
    assert "memory source=efi-dtb" in text
else:
    assert ram == [(0x80000000, 0x80000000 + expected_bytes)]
    assert "memory source=opensbi-dtb" in text

# Use a host set as an independent oracle, not the guest bitmap/index algorithm.
expected = set()
for start, end in ram:
    expected.update(range((start + page - 1) // page, end // page))
for start, end in reserved:
    for rs, re_ in ram:
        left, right = max(start, rs), min(end, re_)
        if left < right:
            expected.difference_update(range(left // page, (right + page - 1) // page))
actual = set()
for start, end in usable:
    assert start % page == end % page == 0
    frames = set(range(start // page, end // page))
    assert not actual & frames, "overlapping usable regions"
    actual.update(frames)
assert actual == expected, "usable regions do not equal RAM minus reservations"
for start, end in metadata + dtb + initrd:
    assert any(rs <= start and end <= re_ for rs, re_ in reserved), "boot data not reserved"
kernel_start = int(re.search(r"^kernel_start\s+= (0x[0-9a-f]+)$", text, re.M)[1], 16)
kernel_end = int(re.search(r"^kernel_end\s+= (0x[0-9a-f]+)$", text, re.M)[1], 16)
assert any(start <= kernel_start and kernel_end <= end for start, end in reserved)
assert any(start <= metadata[0][0] and metadata[0][1] <= end for start, end in ram)
assert metadata[0][1] - metadata[0][0] >= (len(actual) + 7) // 8
counts = re.search(r"managed-frames=(\d+) free-frames=(\d+)", text)
assert counts and int(counts[1]) == int(counts[2]) == len(actual)
assert "Gensokyo: frame checks passed" in text
stress = re.search(r"frame stress passed allocated=(\d+) recovered=(\d+)", text)
if "memory-stress" in Path(log_path).name:
    assert stress and int(stress[1]) == int(stress[2]) == len(actual)
Path(log_path).with_suffix(".memory.json").write_text(
    json.dumps({"arch": arch, "ram_bytes": expected_bytes, "managed_frames": len(actual),
                "stress": bool(stress), "initrd": initrd}, indent=2) + "\n"
)
print(f"PASS: {arch}/{memory}: RAM, holes, reservations, metadata and {len(actual)} frames")
