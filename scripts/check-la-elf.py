#!/usr/bin/env python3
"""Validate positive and negative LoongArch64 initrd user-elf runs."""

import json
import re
import sys
from pathlib import Path

mode, log_path = sys.argv[1], sys.argv[2]
assert mode in ("positive", "negative"), f"unknown mode: {mode}"
text = Path(log_path).read_text()

assert "Gensokyo: entered Rust (arch=loongarch64)" in text
assert "Gensokyo: the clock counts " in text
assert "Gensokyo: PANIC:" not in text, "kernel panicked during LA64 user-elf run"
assert "Gensokyo: TRAP " not in text, "kernel took fatal trap during LA64 user-elf run"
assert "Gensokyo: boot ok (arch=loongarch64)" in text
assert "Gensokyo: shutdown" in text

if mode == "negative":
    assert "LA64_INITRD_OK" not in text
    assert "LA64_INITRD_FAIL" not in text
    assert "WrongArchitecture" in text, "RV64 ELF was not rejected with WrongArchitecture"
    assert "Gensokyo: user elf did not run: validator rejected the image" in text
    Path(log_path).with_suffix(".check.json").write_text(
        json.dumps({"arch": "loongarch64", "mode": "negative", "rejected": "WrongArchitecture"}, indent=2) + "\n"
    )
    print("PASS: loongarch64/user-elf-negative: rejected RV64 ELF cleanly and booted to shutdown")
    sys.exit(0)

assert "LA64_WRITEV_OK" in text, "missing writev payload"
assert "LA64_INITRD_OK" in text, "missing LA64 initrd success marker"
assert "LA64_INITRD_FAIL" not in text, "LA64 initrd user program reported failure"
assert "Gensokyo: user elf program result: Exited(0)" in text
assert "Gensokyo: user elf: unsupported syscalls count=0" in text

family = re.search(r"Gensokyo: user elf: process family children=(\d+) reaped=(\d+)", text)
assert family and int(family[1]) == 1 and int(family[2]) == 2, f"unexpected family counts: {family}"
live = re.search(r"Gensokyo: user elf: live processes after the run: (\d+)", text)
assert live and int(live[1]) == 0, "processes left alive"

frames = re.search(r"free frames before=(\d+) after=(\d+)", text)
assert frames and frames[1] == frames[2], f"frame leak across user-elf: {frames.groups() if frames else None}"

initial_heap = re.search(
    r"Gensokyo: heap checks passed \([^)]*\) free=(\d+) live=0 largest=(\d+)",
    text,
)
assert initial_heap, "missing initial heap baseline"

heap = re.search(
    r"Gensokyo: user elf: heap peak-used=(\d+) before-family-free=(\d+) before-family-largest=(\d+) after-family-free=(\d+)",
    text,
)
assert heap, "missing user-elf heap accounting"
assert int(heap[4]) == int(initial_heap[1]), (
    f"heap leak across user-elf: initial={initial_heap[1]} after={heap[4]}"
)
assert int(heap[2]) <= int(heap[4]), (
    f"unexpected heap growth before/after family: {heap.groups()}"
)

Path(log_path).with_suffix(".check.json").write_text(
    json.dumps(
        {
            "arch": "loongarch64",
            "mode": "positive",
            "children": int(family[1]),
            "reaped": int(family[2]),
            "free_frames": int(frames[2]),
            "initial_heap_free": int(initial_heap[1]),
            "before_family_free": int(heap[2]),
            "after_family_free": int(heap[4]),
            "heap_peak": int(heap[1]),
        },
        indent=2,
    )
    + "\n"
)
print("PASS: loongarch64/user-elf: initrd LP64S ELF ran full syscall/clone/readv/mmap checks, 0 unknown syscalls, frames & heap balanced")
