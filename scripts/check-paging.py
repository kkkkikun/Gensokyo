#!/usr/bin/env python3
"""Check paging state and hardware faults against the exact executed ELF."""

import json
import re
import subprocess
import sys
from pathlib import Path

arch, kind, log_path, elf_path = sys.argv[1:5]
known_pnx = len(sys.argv) == 6 and sys.argv[5] == "--known-qemu-pnx"
text = Path(log_path).read_text()
subprocess.run([sys.executable, str(Path(__file__).with_name("check-heap.py")), arch, log_path], check=True)
symbols = {}
for line in subprocess.check_output(["readelf", "-sW", elf_path], text=True).splitlines():
    fields = line.split()
    if len(fields) >= 8 and fields[0].endswith(":") and fields[0][:-1].isdigit():
        symbols[fields[-1]] = int(fields[1], 16)


def csr(name):
    match = re.search(rf"\b{name}=(0x[0-9a-f]+)\b", text)
    assert match, f"missing {name}"
    return int(match[1], 16)


assert f"Gensokyo: paging enabled (arch={arch})" in text
assert "Gensokyo: paging checks passed (alias, remap, unmap, frame recycle)" in text
counts = re.search(r"page-table-frames=(\d+) free-after-paging=(\d+)", text)
managed = re.search(r"managed-frames=(\d+)", text)
assert counts and managed
assert int(counts[1]) > 0 and int(counts[1]) + int(counts[2]) == int(managed[1])
if arch == "riscv64":
    assert csr("satp") >> 60 == 8, "Sv39 is not active"
else:
    assert csr("crmd") & 0x1F == 16 and "dmw=0" in text
    assert csr("pgdl") != csr("pgdh"), "LA needs distinct low/high roots"
    assert int(re.search(r"refills=(\d+)", text)[1]) > 0

result = {"arch": arch, "kind": kind, "table_frames": int(counts[1])}
assert "Gensokyo: PANIC:" not in text
if known_pnx:
    # Narrowly recognize the observed QEMU 10.0.2 recursive BADI-fetch failure.
    # This is not evidence that the kernel's PNX handler has executed correctly.
    assert arch == "loongarch64" and kind == "noexec"
    assert "Gensokyo: paging probe kind=noexec target=0x1000000000" in text
    assert "Gensokyo: TRAP " not in text and "Gensokyo: boot ok" not in text
    trace = Path(log_path).with_suffix(".qemu.log").read_text()
    events = re.findall(r"loongarch_cpu_do_interrupt enter: pc ([0-9a-f]+) ERA ([0-9a-f]+).*exception: 6 \(Page Not Executable exception\)", trace)
    assert len(events) >= 2
    assert all(int(pc, 16) == 0x1000000000 and int(era, 16) == 0 for pc, era in events)
    assert not re.search(r"cause 6(?:\D|$)", trace), "PNX reached the vector; investigate instead"
    result.update(status="XFAIL", reason="QEMU 10.0.2 recursive NX fetch before EENTRY", repeated_pnx=len(events))
    Path(log_path).with_suffix(".paging.json").write_text(json.dumps(result, indent=2) + "\n")
    print(f"XFAIL: {arch}/paging-noexec: QEMU repeats PNX before EENTRY; kernel handler unverified")
    sys.exit(0)
if kind == "normal":
    assert f"Gensokyo: boot ok (arch={arch})" in text
    assert "Gensokyo: TRAP " not in text and "Gensokyo: shutdown" in text
else:
    target = {
        "unmapped": 0x1000000000,
        "text-write": symbols["kernel_text_start"],
        "ro-write": symbols["kernel_rodata_start"],
        "noexec": 0x1000000000,
    }[kind]
    assert f"Gensokyo: paging probe kind={kind} target={target:#x}" in text
    pc = target if kind == "noexec" else symbols[
        f"{arch}_paging_{'load' if kind == 'unmapped' else 'store'}_pc"
    ]
    header = re.search(r"^Gensokyo: TRAP arch=(\w+) cause=([\w-]+) pc=(0x[0-9a-f]+)$", text, re.M)
    assert header and header[1] == arch and int(header[3], 16) == pc, "wrong fault PC"
    assert text.count("Gensokyo: TRAP ") == 1
    assert csr("fault-address") == target
    assert "Gensokyo: fatal exception; shutdown" in text and "Gensokyo: boot ok" not in text
    if arch == "riscv64":
        code, reason = {
            "unmapped": (13, "load-page-fault"),
            "text-write": (15, "store-page-fault"),
            "ro-write": (15, "store-page-fault"),
            "noexec": (12, "instruction-page-fault"),
        }[kind]
        assert csr("scause") == code and csr("sepc") == pc
        assert csr("stval") == target and csr("sstatus") & (1 << 8)
    else:
        code, reason = {
            "unmapped": (1, "load-page-invalid"),
            "text-write": (4, "page-modification-fault"),
            "ro-write": (4, "page-modification-fault"),
            "noexec": (6, "page-not-executable"),
        }[kind]
        assert (csr("estat") >> 16) & 0x3F == code
        assert (csr("estat") >> 22) & 0x1FF == 0
        assert csr("era") == pc and csr("badv") == target and csr("prmd") & 3 == 0
    assert header[2] == reason, "wrong fault classification"
    prefix = "x" if arch == "riscv64" else "r"
    raw = re.findall(rf"^\s+{prefix}(\d{{2}})=(0x[0-9a-f]+)$", text, re.M)
    registers = {int(index): int(value, 16) for index, value in raw}
    assert len(raw) == 32 and set(registers) == set(range(32)) and registers[0] == 0
    sp, a0 = (2, 10) if arch == "riscv64" else (3, 4)
    assert registers[sp] % 16 == 0
    assert symbols["boot_stack_bottom"] < registers[sp] <= symbols["boot_stack_top"]
    assert registers[a0] == target
    result.update(pc=hex(pc), target=hex(target), code=code)

Path(log_path).with_suffix(".paging.json").write_text(json.dumps(result, indent=2) + "\n")
print(f"PASS: {arch}/paging-{kind}: active MMU, alias lifecycle, accounting" +
      (", exact hardware fault" if kind != "normal" else ""))
