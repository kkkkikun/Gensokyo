#!/usr/bin/env python3
"""Validate that a nested supervisor trap does not reuse the outer frame.

The probe faults once inside the trap handler. The nested trap must build its
frame below the live outer frame, so the two reported frame regions must not
overlap at all. The log carries the real frame size, so the checker compares
the two frame intervals instead of only comparing two different addresses.

The outer frame must also still hold the content it saved: the interrupted
`t0` sentinel is read back out of the outer frame while the nested trap is
being handled. The run is fatal by design and must not continue to boot.
"""

import json
import re
import sys
from pathlib import Path

log_path = sys.argv[1]
arch = sys.argv[2] if len(sys.argv) > 2 else "riscv64"
text = Path(log_path).read_text()

# The sentinel the illegal instruction probe loads into `t0` before it faults.
# The outer frame must still hold it while the nested trap is handled.
OUTER_T0_SENTINEL = 0x13579

frames = re.findall(
    r"^Gensokyo: nested trap probe frame=(0x[0-9a-f]+) frame-size=(\d+) "
    r"interrupted-sp=(0x[0-9a-f]+) outer-frame=(0x[0-9a-f]+) outer-t0=(0x[0-9a-f]+)$",
    text,
    re.M,
)
assert len(frames) == 2, f"expected two nested trap frames, found {len(frames)}"

outer_frame = int(frames[0][0], 16)
outer_size = int(frames[0][1])
outer_sp = int(frames[0][2], 16)
outer_known = int(frames[0][3], 16)
outer_t0 = int(frames[0][4], 16)

nested_frame = int(frames[1][0], 16)
nested_size = int(frames[1][1])
nested_sp = int(frames[1][2], 16)
nested_known_outer = int(frames[1][3], 16)
nested_outer_t0 = int(frames[1][4], 16)

assert outer_size == nested_size, (
    f"the two frames report different sizes: {outer_size} and {nested_size}"
)
assert outer_size > 0, "the reported frame size is empty"

# The outer trap is the first one, so it does not know an outer frame yet.
assert outer_known == 0, f"the first trap already knew an outer frame: {outer_known:#x}"
assert outer_t0 == 0, f"the first trap read a non-zero outer sentinel: {outer_t0:#x}"

# The nested trap must point back at the frame of the outer trap.
assert nested_known_outer == outer_frame, (
    f"the nested trap did not find the outer frame: {nested_known_outer:#x} != {outer_frame:#x}"
)

# The frame regions must not overlap. This is the actual invariant: a nested
# trap that reused the outer frame region would corrupt the live outer frame.
assert nested_frame != outer_frame, "the nested trap reused the outer frame address"
assert nested_frame + nested_size <= outer_frame, (
    "the nested frame region overlaps the outer frame region: "
    f"nested=[{nested_frame:#x},{nested_frame + nested_size:#x}) "
    f"outer=[{outer_frame:#x},{outer_frame + outer_size:#x})"
)
assert nested_frame < outer_frame, "the nested frame is not below the outer frame"

# The nested trap interrupted the outer handler, so its saved stack pointer is
# below the outer frame.
assert nested_sp < outer_frame, (
    "the nested trap did not interrupt inside the outer handler"
)
assert nested_sp < outer_sp, (
    "the nested trap did not interrupt below the outer stack pointer"
)

# The outer frame still holds the content it saved.
assert nested_outer_t0 == OUTER_T0_SENTINEL, (
    f"the outer frame lost its saved t0: {nested_outer_t0:#x} != {OUTER_T0_SENTINEL:#x}"
)

assert "Gensokyo: nested trap probe target=0xdead0000" in text
assert "Gensokyo: TRAP " in text, "the nested fault was not reported"
assert "Gensokyo: boot ok" not in text, "the kernel continued after a fatal fault"
assert "Gensokyo: PANIC:" not in text

Path(log_path).with_suffix(".check.json").write_text(
    json.dumps(
        {
            "outer_frame": "0x%x" % outer_frame,
            "outer_frame_size": outer_size,
            "nested_frame": "0x%x" % nested_frame,
            "nested_frame_size": nested_size,
            "regions_disjoint": nested_frame + nested_size <= outer_frame,
            "outer_t0": "0x%x" % nested_outer_t0,
            "outer_t0_intact": nested_outer_t0 == OUTER_T0_SENTINEL,
            "nested_interrupted_sp": "0x%x" % nested_sp,
        },
        indent=2,
    )
    + "\n"
)
print(
    f"PASS: {arch}/nested-trap: nested frame region below and disjoint from "
    "the outer frame region, outer frame content intact"
)
