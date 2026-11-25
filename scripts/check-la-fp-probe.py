#!/usr/bin/env python3
"""Verify LoongArch64 scalar FP initialization, preservation, fork isolation, fault/timeout scrub, and LP64D ABI."""
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
readelf = Path(sys.argv[2]).read_text(encoding="utf-8", errors="replace")
disasm = Path(sys.argv[3]).read_text(encoding="utf-8", errors="replace")

assert namespace_heap_verified(text)
assert "DOUBLE-FLOAT" in readelf or "DOUBLE_FLOAT" in readelf, f"fp_fork ELF was not LP64D:\n{readelf}"
assert any(op in disasm for op in ("fst.d", "fld.d")), "fp_fork disassembly contains no hardware FP loads/stores"

p_fault = text.index("Gensokyo: disk suite begin: /musl/basic/01_fp_dirty_fault")
p_loop = text.index("Gensokyo: disk suite begin: /musl/basic/02_fp_dirty_loop")
p_state = text.index("Gensokyo: disk suite begin: /musl/basic/03_fp_state")
p_fork = text.index("Gensokyo: disk suite begin: /musl/basic/04_fp_fork")
p_clean = text.index("Gensokyo: disk suite begin: /musl/basic/05_fp_clean_after")
assert p_fault < p_loop < p_state < p_fork < p_clean

assert "disk suite result: /musl/basic/01_fp_dirty_fault: Faulted(UserFault { cause: 2, fault_address: 536870912" in text[p_fault:p_loop]
assert "disk suite result: /musl/basic/02_fp_dirty_loop: timed-out" in text[p_loop:p_state]
assert "Gensokyo: watchdog interrupt: code=0/ti " in text[p_loop:p_state]

assert text.count("FP-PAYLOAD-START\n") == 1 and text.count("FP-PAYLOAD-END\n") == 1
interval = text.split("FP-PAYLOAD-START\n", 1)[1].split("FP-PAYLOAD-END\n", 1)[0]
assert interval.startswith("FP-STATE-SNAPSHOTS\n"), "kernel transition output polluted FP payload"
payload = interval.split("FP-STATE-SNAPSHOTS\n", 1)[1].splitlines()[0]
assert interval == "FP-STATE-SNAPSHOTS\n" + payload + "\n"
assert len(payload) == 99 * 16 and re.fullmatch(r"[0-9a-f]+", payload)
values = [int(payload[i : i + 16], 16) for i in range(0, len(payload), 16)]

rounds = [
    (0xFFFFFFFFDEAD0000, 0x00150200),
    (0x7FF0000000000001, 0x000A0100),
    (0x80000000BEEF0000, 0x001F0305),
]
for idx, (base, fcsr_val) in enumerate(rounds):
    got = values[idx * 33 : (idx + 1) * 33]
    expected = [base + r for r in range(32)] + [fcsr_val]
    assert got == expected, (idx, [hex(x) for x in got], [hex(x) for x in expected])

assert "disk suite result: /musl/basic/03_fp_state: exited=0" in text[p_state:p_fork]
state_resumptions = re.findall(r"context resumptions: (\d+)", text[p_state:p_fork])
assert len(state_resumptions) == 1 and int(state_resumptions[0]) >= 5

assert "FP FORK/ISOLATION/LP64D/ABI OK\n" in text[p_fork:p_clean]
assert "FP PROBE COMPLETE\n" in text[p_fork:p_clean]
assert "disk suite result: /musl/basic/04_fp_fork: exited=0" in text[p_fork:p_clean]

assert "FP POST-FORK FRESH ENTRY ZEROED OK\n" in text[p_clean:]
assert "disk suite result: /musl/basic/05_fp_clean_after: exited=0" in text[p_clean:]

assert "FP FAIL" not in text
assert "Gensokyo: PANIC:" not in text and "Gensokyo: TRAP " not in text
assert text.count("unsupported syscalls count=0 first=0 last=0") == 5
assert text.count("watchdog disarmed: ecfg-after=0") == 5
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 5
for before, after, live, heap_before, heap_after in accounts:
    assert before == after and live == "0" and heap_before == heap_after
assert "Gensokyo: boot ok (arch=loongarch64)" in text and "Gensokyo: shutdown" in text
print("PASS: LA64 FP zero-init, 32-FPR+FCSR0 RESUME/yield/SP0/File preserve, fork inheritance/isolation, LP64D ABI, fault/timeout scrub & reclamation")
