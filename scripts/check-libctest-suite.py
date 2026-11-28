#!/usr/bin/env python3
"""Check the original libctest wrapper and every case listed on its disk."""

import argparse
import json
import re
from pathlib import Path

from resource_accounting import namespace_heap_verified


CASE_COUNTS = {"static": 107, "dynamic": 110}
MARKER = re.compile(r"========== (START|END) entry-(static|dynamic)\.exe (\S+) ==========")


def read_cases(directory: Path, flavor: str) -> list[tuple[str, str]]:
    expected = []
    for entry, count in CASE_COUNTS.items():
        lines = (directory / f"{flavor}.{entry}.sh").read_text().splitlines()
        commands = [line.split() for line in lines if line.strip()]
        prefix = ["./runtest.exe", "-w", f"entry-{entry}.exe"]
        if any(len(parts) != 4 or parts[:3] != prefix for parts in commands):
            raise ValueError(f"{flavor}/{entry}: unexpected original case command")
        names = [parts[3] for parts in commands]
        if len(names) != count or len(set(names)) != count:
            raise ValueError(f"{flavor}/{entry}: expected {count} distinct cases, found {len(names)}")
        expected.extend((entry, name) for name in names)
    return expected


def check_suite(text: str, flavor: str, expected: list[tuple[str, str]], mode: str = "suite") -> dict:
    label = f"libctest-{flavor}"
    group_start = f"#### OS COMP TEST GROUP START {label} ####"
    group_end = f"#### OS COMP TEST GROUP END {label} ####"
    errors = []
    if mode == "suite":
        if text.count(group_start) != 1 or text.count(group_end) != 1 or text.index(group_start) > text.index(group_end):
            errors.append("missing or unordered group markers")
        group, _, after_group = text.partition(group_start)[2].partition(group_end)
        results = re.findall(
            rf"^Gensokyo: disk suite result: /{flavor}/busybox: (.+)$", after_group, re.M,
        )
        if results != ["exited=0"]:
            errors.append(f"outer shell results after END: {results}")
        runs = 1
    else:
        group = text
        commands = re.findall(r"^Gensokyo: boot command: (.+)$", text, re.M)
        if commands != [f"{label}-{entry}" for entry in CASE_COUNTS]:
            errors.append(f"unexpected case commands: {commands}")
        results = re.findall(
            rf"^Gensokyo: disk suite result: /{flavor}/busybox: (.+)$", text, re.M,
        )
        runs = len(CASE_COUNTS)
        # Original case scripts can return 1 even after every case reports
        # Pass!. Validate each original outcome below.
        if len(results) != runs or any(value not in ("exited=0", "Exited(1)") for value in results):
            errors.append(f"case shell results: {results}")
    if "Gensokyo: shutdown" not in text or re.search(r"Gensokyo: (PANIC:|TRAP )", text):
        errors.append("missing clean kernel shutdown")
    unsupported = re.findall(r"^Gensokyo: user elf: unsupported syscalls count=(\d+).*$", text, re.M)
    if unsupported != ["0"] * runs:
        errors.append(f"syscall audit: {unsupported}")
    try:
        balanced_heap = namespace_heap_verified(text)
    except AssertionError as error:
        errors.append(f"heap audit: {error}")
        balanced_heap = False
    if not balanced_heap or not re.search(
        r"^Gensokyo: root namespace frames released: free=(\d+)->\1 balanced=true$", text, re.M,
    ):
        errors.append("namespace resource accounting failed")
    if re.findall(r"^Gensokyo: user elf: live processes after the run: (\d+)$", text, re.M) != ["0"] * runs:
        errors.append("unexpected process accounting")

    starts = []
    ends = []
    cases = {}
    active = None
    failures = []
    for line in group.splitlines():
        if match := MARKER.fullmatch(line):
            event, entry, name = match.groups()
            case = (entry, name)
            if event == "START":
                starts.append(case)
                if active is not None:
                    errors.append(f"nested case START: {active} then {case}")
                active = case
                cases.setdefault(case, {"pass_markers": 0, "failure_lines": []})
            else:
                ends.append(case)
                if active != case:
                    errors.append(f"mismatched case END: {active} then {case}")
                active = None
        elif active is not None:
            if line == "Pass!":
                cases[active]["pass_markers"] += 1
            elif line.startswith("FAIL ") or "sigtimedwait failed:" in line:
                cases[active]["failure_lines"].append(line)
        elif line.startswith("FAIL ") or "sigtimedwait failed:" in line:
            failures.append(line)
    if starts != expected or ends != expected:
        errors.append(f"case order or count mismatch: {len(starts)} starts, {len(ends)} ends, {len(expected)} expected")
    if failures:
        errors.append("test runner failures outside case boundaries")

    modes = {}
    for entry, count in CASE_COUNTS.items():
        unsuccessful = []
        for mode, name in expected:
            if mode != entry:
                continue
            observed = cases.get((entry, name))
            if observed != {"pass_markers": 1, "failure_lines": []}:
                unsuccessful.append({"name": name, "observed": observed})
        modes[entry] = {
            "expected": count,
            "passed": count - len(unsuccessful),
            "unsuccessful": unsuccessful,
        }
    return {"flavor": flavor, "mode": mode, "shell_results": results, "modes": modes,
            "errors": errors, "harness_failures": failures}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("flavor", choices=("musl", "glibc"))
    parser.add_argument("evidence", type=Path)
    parser.add_argument("--mode", choices=("suite", "cases"), default="suite")
    args = parser.parse_args()
    try:
        expected = read_cases(args.evidence, args.flavor)
    except ValueError as error:
        parser.error(str(error))
    text = (args.evidence / f"{args.flavor}.serial.log").read_text(errors="replace")
    summary = check_suite(text, args.flavor, expected, args.mode)
    (args.evidence / f"{args.flavor}.summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    for error in summary["errors"]:
        print(error)
    incomplete = False
    for entry, result in summary["modes"].items():
        print(f"libctest {args.flavor}/{entry}: {result['passed']}/{result['expected']} passed")
        for case in result["unsuccessful"][:10]:
            print(f"{entry}/{case['name']}: {case['observed']}")
        incomplete |= result["passed"] != result["expected"]
    return int(incomplete or bool(summary["errors"]))


if __name__ == "__main__":
    raise SystemExit(main())
