#!/usr/bin/env python3
"""Validate real exception reports against the exact ELF that QEMU executed."""

import json
import re
import subprocess
import sys
from pathlib import Path

arch, kind, log_path, elf_path = sys.argv[1:]
text = Path(log_path).read_text()
output = subprocess.check_output(["readelf", "-sW", elf_path], text=True)
symbols = {}
for line in output.splitlines():
    fields = line.split()
    if len(fields) >= 8 and fields[0].endswith(":") and fields[0][:-1].isdigit():
        symbols[fields[-1]] = int(fields[1], 16)

expected_pc = symbols[f"{arch}_probe_{kind}_pc"]
reason = {"illegal": "illegal-instruction", "breakpoint": "breakpoint"}[kind]
header = re.search(
    r"^Gensokyo: TRAP arch=(\w+) cause=([\w-]+) pc=(0x[0-9a-f]+)$", text, re.M
)
assert header and header[1] == arch and header[2] == reason, "wrong trap classification"
assert int(header[3], 16) == expected_pc, "trap PC does not match the faulting instruction"
assert text.count("Gensokyo: TRAP ") == 1, "missing or repeated exception report"
assert "Gensokyo: trap handler ready" in text
assert "Gensokyo: BSS/data checks passed" in text
assert "Gensokyo: fatal exception; shutdown" in text
assert "Gensokyo: PANIC:" not in text and "Gensokyo: boot ok" not in text
assert "fault-address=not-applicable" in text, "non-memory exception mislabeled as address"

prefix = "x" if arch == "riscv64" else "r"
raw_registers = re.findall(rf"^\s+{prefix}(\d{{2}})=(0x[0-9a-f]+)$", text, re.M)
registers = {int(index): int(value, 16) for index, value in raw_registers}
assert len(raw_registers) == 32 and set(registers) == set(range(32)), "incomplete GPR dump"
assert registers[0] == 0
sp, a0, t0, t1, t2 = (2, 10, 5, 6, 7) if arch == "riscv64" else (3, 4, 12, 13, 14)
assert registers[t0] == 0x13579 and registers[t1] == 0x2468A
assert registers[a0] == 0x1122, "a0 was overwritten before capture"
assert registers[sp] == registers[t2], "saved SP is not the interrupted SP"
assert registers[sp] % 16 == 0
assert symbols["boot_stack_bottom"] < registers[sp] <= symbols["boot_stack_top"]
assert symbols["kernel_start"] <= registers[1] < symbols["boot_stack_bottom"]


def csr(name):
    return int(re.search(rf"\b{name}=(0x[0-9a-f]+)\b", text)[1], 16)


if arch == "riscv64":
    assert csr("scause") == (2 if kind == "illegal" else 3)
    assert csr("sepc") == expected_pc and csr("sstatus") & (1 << 8), "not an S-mode trap"
else:
    assert (csr("estat") >> 16) & 0x3F == (13 if kind == "illegal" else 12)
    assert (csr("estat") >> 22) & 0x1FF == 0
    assert csr("era") == expected_pc and csr("prmd") & 3 == 0
    assert csr("crmd") & 0x1F == 16 and csr("ecfg") & 0x70000 == 0

Path(log_path).with_suffix(".check.json").write_text(
    json.dumps({"arch": arch, "cause": reason, "pc": hex(expected_pc), "registers": 32}, indent=2)
    + "\n"
)
print(f"PASS: {arch}/{kind}: exact PC, cause, 32 GPRs, sentinels and original SP")
