#!/usr/bin/env python3
"""Verify RISC-V floating-point initialization, preservation, fork isolation, fault/timeout cleanup, and RVC LP64D ABI."""
from pathlib import Path
import re
import sys
from resource_accounting import namespace_heap_verified

text = Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
readelf = Path(sys.argv[2]).read_text(encoding="utf-8", errors="replace")
disasm = Path(sys.argv[3]).read_text(encoding="utf-8", errors="replace")

assert namespace_heap_verified(text)
assert "RVC, double-float ABI" in readelf, "fp_fork ELF was not built with RVC double-float ABI"
assert any(op in disasm for op in ("c.fsdsp", "c.fsd")), "fp_fork disassembly contains no compressed FP stores"

# Verify execution order: dirty_fault and dirty_loop must run BEFORE fp_state so fresh zero init is proven after both.
p_fault = text.index("Gensokyo: disk suite begin: /musl/basic/01_fp_dirty_fault")
p_loop = text.index("Gensokyo: disk suite begin: /musl/basic/02_fp_dirty_loop")
p_state = text.index("Gensokyo: disk suite begin: /musl/basic/03_fp_state")
p_fork = text.index("Gensokyo: disk suite begin: /musl/basic/04_fp_fork")
p_clean = text.index("Gensokyo: disk suite begin: /musl/basic/05_fp_clean_after")
assert p_fault < p_loop < p_state < p_fork < p_clean

assert "disk suite result: /musl/basic/01_fp_dirty_fault: Faulted(UserFault { cause: 15, fault_address: 536870912" in text[p_fault:p_loop]
assert "disk suite result: /musl/basic/02_fp_dirty_loop: timed-out" in text[p_loop:p_state]

# Verify fp_state: no payload corruption, exact 99 64-bit slots (3 rounds x (32 FPR + fcsr)).
assert text.count("FP-PAYLOAD-START\n") == 1 and text.count("FP-PAYLOAD-END\n") == 1
interval = text.split("FP-PAYLOAD-START\n", 1)[1].split("FP-PAYLOAD-END\n", 1)[0]
assert interval.startswith("FP-STATE-SNAPSHOTS\n"), "kernel transition output polluted FP payload"
payload = interval.split("FP-STATE-SNAPSHOTS\n", 1)[1].splitlines()[0]
assert interval == "FP-STATE-SNAPSHOTS\n" + payload + "\n"
assert len(payload) == 99 * 16 and re.fullmatch(r"[0-9a-f]+", payload)
values = [int(payload[i : i + 16], 16) for i in range(0, len(payload), 16)]

rounds = [
    (0xFFFFFFFFDEAD0000, 0x75),
    (0x7FF0000000000001, 0x5A),
    (0x80000000BEEF0000, 0x2F),
]
for idx, (base, fcsr_val) in enumerate(rounds):
    got = values[idx * 33 : (idx + 1) * 33]
    expected = [base + r for r in range(32)] + [fcsr_val]
    assert got == expected, (idx, [hex(x) for x in got], [hex(x) for x in expected])

assert "disk suite result: /musl/basic/03_fp_state: exited=0" in text[p_state:p_fork]
state_resumptions = re.findall(r"context resumptions: (\d+)", text[p_state:p_fork])
assert len(state_resumptions) == 1 and int(state_resumptions[0]) >= 5

assert "FP FORK/ISOLATION/RVC/ABI OK\n" in text[p_fork:p_clean]
assert "FP PROBE COMPLETE\n" in text[p_fork:p_clean]
assert "disk suite result: /musl/basic/04_fp_fork: exited=0" in text[p_fork:p_clean]

assert "FP POST-FORK FRESH ENTRY ZEROED OK\n" in text[p_clean:]
assert "disk suite result: /musl/basic/05_fp_clean_after: exited=0" in text[p_clean:]

assert "FP FAIL" not in text
assert "Gensokyo: PANIC:" not in text and "Gensokyo: TRAP " not in text
assert text.count("unsupported syscalls count=0 first=0 last=0") == 5
accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", text, re.M)
assert len(accounts) == 5
for before, after, live, heap_before, heap_after in accounts:
    assert before == after and live == "0" and heap_before == heap_after
assert "Gensokyo: boot ok" in text and "Gensokyo: shutdown" in text
print("PASS: RV64 FP zero-init, 32-FPR+fcsr RESUME/yield/SP0/File preserve, fork inheritance/isolation, RVC LP64D ABI, fault/timeout scrub & reclamation")
