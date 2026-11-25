#!/usr/bin/env python3
"""Preserve early LTP startup/harness observations without inventing passes."""
from pathlib import Path
import hashlib
import json
import re
import sys
from resource_accounting import namespace_heap_verified

directory = Path(sys.argv[1])
qemu_status = int(sys.argv[2])
before, after = sys.argv[3:5]
arch = sys.argv[5] if len(sys.argv) > 5 else "riscv64"
asset_sha256 = {
    "riscv64": "2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087",
    "loongarch64": "3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b",
}[arch]
if len(sys.argv) > 6 and sys.argv[6] != asset_sha256:
    raise ValueError("Probe and report release digests disagree")
text = (directory / "serial.log").read_text(encoding="utf-8", errors="replace")
selection_path = directory / "selection.json"
selection = json.loads(selection_path.read_text(encoding="utf-8")) if selection_path.exists() else {"profile": "core", "programs": ["exit01", "getpid01", "getppid01"]}
selected = selection["programs"]
problems = []
try:
    namespace_ok = namespace_heap_verified(text)
except AssertionError as error:
    namespace_ok = False
    problems.append("namespace audit: " + str(error))
starts = list(re.finditer(r"^Gensokyo: disk suite begin: (.+)$", text, re.M))
rows = []
for index, start in enumerate(starts):
    payload = text[start.start():starts[index+1].start() if index+1 < len(starts) else len(text)]
    path = start[1]
    name = f"case-{index:02d}.serial.log"
    (directory / name).write_text(payload, encoding="utf-8")
    results = re.findall(r"^Gensokyo: disk suite result: " + re.escape(path) + r": (.+)$", payload, re.M)
    result = results[0] if len(results) == 1 else "incomplete"
    observation = ("loader_rejected" if result.startswith("rejected=") else "timed_out" if result.startswith("timed-out")
                   else "user_fault" if result.startswith("Faulted(") else "signal" if result.startswith("Signaled(")
                   else "exited" if result.startswith(("exited=", "Exited(")) else "incomplete")
    accounts = re.findall(r"frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$", payload, re.M)
    balanced = len(accounts) == 1 and accounts[0][0] == accounts[0][1] and accounts[0][2] == "0" and namespace_ok
    if not balanced or observation == "incomplete": problems.append(path + ": incomplete/resources")
    rows.append({"argv": [path], "cwd": str(Path(path).parent), "observation": observation, "kernel_result": result,
                 "raw_message_lines": [line for line in payload.splitlines() if re.search(r"\b(?:TPASS|TFAIL|TBROK|TCONF|TWARN|PASS|FAIL|BROK|CONF|WARN)\b", line)],
                 "unsupported_calls": re.findall(r"unsupported syscalls count=(\d+) first=(\d+) last=(\d+)", payload),
                 "balanced_resources": balanced, "heap_scope": "namespace", "serial_log": name, "ltp_verdict": "not_adjudicated"})
observed = {row["argv"][0] for row in rows}
expected = {f"/{flavor}/ltp/testcases/bin/{name}" for flavor in ("musl", "glibc") for name in selected}
if len(observed) != len(rows): problems.append("duplicate ELF attempt")
if observed - expected: problems.append("unselected ELF attempt")
for flavor in ("musl", "glibc"):
    for name in selected:
        path = f"/{flavor}/ltp/testcases/bin/{name}"
        if path not in observed:
            rows.append({"argv": [path], "cwd": str(Path(path).parent), "observation": "not_run", "reason": "not_discovered; inspect dump/inventory logs", "kernel_result": None, "raw_message_lines": [], "ltp_verdict": "not_adjudicated"})
if qemu_status or before != after: problems.append("QEMU status/subset image integrity")
if not starts: problems.append("no actual ELF attempt")
if any(s in text for s in ("Gensokyo: PANIC:", "Gensokyo: TRAP ")): problems.append("fatal kernel diagnostic")
# Existing replay fixtures for the original RV report predate the arch marker.
boot_marker = f"Gensokyo: boot ok (arch={arch})" if len(sys.argv) > 5 else "Gensokyo: boot ok"
if boot_marker not in text or "Gensokyo: shutdown" not in text: problems.append("incomplete boot/shutdown")
summary = {"schema": 1, "selection": selection, "scope": "selected original release LTP ELFs on subset filesystem; not platform environment", "cases": rows,
           "runtime_adaptation": (directory / "runtime-adaptation.txt").read_text(encoding="utf-8") if (directory / "runtime-adaptation.txt").exists() else None,
           "qemu_status": qemu_status, "subset_image_sha256_before": before, "subset_image_sha256_after": after,
           "release": "pre-20250615", "release_source_ref": "4b40ee92e8b594fb20e3957ebc2f79ad43aca538",
           "arch": arch, "original_asset_sha256": asset_sha256,
           "serial_sha256": hashlib.sha256((directory / "serial.log").read_bytes()).hexdigest(), "integrity_problems": problems,
           "ltp_pass_count": None, "platform_score_confirmed": False}
(directory / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
print("LTP EARLY OBSERVATIONS:", json.dumps([{k: row[k] for k in ("argv", "observation", "kernel_result", "raw_message_lines")} for row in rows]))
raise SystemExit(bool(problems))
