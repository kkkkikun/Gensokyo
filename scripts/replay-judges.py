#!/usr/bin/env python3
"""Replay trusted public judges on complete dual-architecture contest logs.

Pass the directory containing judge_<suite>-<libc>.py. These Python scripts
are executed as the current user. Functional raw counts are reported apart
from the six performance sums, without assuming a platform normalization.
"""
import argparse
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile

PERF = dict(lmbench=36, libcbench=27, iozone=20, cyclictest=4, netperf=5, iperf=6)
FUNCTIONAL = ("basic", "busybox", "lua", "libctest", "ltp")


def extract(log, key):
    start = f"#### OS COMP TEST GROUP START {key} ####"
    end = f"#### OS COMP TEST GROUP END {key} ####"
    if log.count(start) != 1 or log.count(end) != 1:
        raise ValueError(f"{key} requires exactly one start and end")
    before, _, group = log.partition(start)
    if end in before:
        raise ValueError(f"{key} ends before it starts")
    return group.partition(end)[0]


def replay(judges, files, perf_only):
    logs = {arch: path.read_text(errors="replace") for arch, path in files.items()}
    results = {}
    with tempfile.TemporaryDirectory() as tmp:
        for suite in list(PERF) + ([] if perf_only else list(FUNCTIONAL)):
            columns = {}
            for libc in ("glibc", "musl"):
                key = f"{suite}-{libc}"
                script = judges / f"judge_{key}.py"
                for arch, log in logs.items():
                    data = extract(log, key)
                    proc = subprocess.run(
                        [sys.executable, "-IB", script], cwd=tmp, input=data.encode(),
                        capture_output=True, timeout=60,
                    )
                    if proc.returncode:
                        raise RuntimeError(f"{key} {arch} failed: {proc.stderr.decode(errors='replace')}")
                    rows = json.loads(proc.stdout)
                    if not isinstance(rows, list) or not rows or (
                        suite in PERF and len(rows) != PERF[suite]
                    ):
                        raise ValueError(f"incomplete judge output for {key} {arch}")
                    for row in rows:
                        if not math.isfinite(row["score"]):
                            raise ValueError(f"invalid score for {key} {arch}")
                        if suite in PERF:
                            value = row.get("res", row.get("result", 0))
                            if not math.isfinite(value) or value <= 0:
                                raise ValueError(f"invalid measurement for {key} {arch}")
                    columns[f"{libc}-{arch}"] = rows
            results[suite] = columns
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("judges", type=Path)
    parser.add_argument("loongarch64", type=Path)
    parser.add_argument("riscv64", type=Path)
    parser.add_argument("--perf-only", action="store_true")
    parser.add_argument("--json", type=Path, help="create a new raw result file")
    args = parser.parse_args()
    files = {"loongarch64": args.loongarch64, "riscv64": args.riscv64}
    results = replay(args.judges.resolve(), files, args.perf_only)
    total = 0.0
    print("suite  glibc-la  glibc-rv  musl-la  musl-rv  sum")
    for suite, columns in results.items():
        scores = [sum(x["score"] for x in rows) for rows in columns.values()]
        print(suite, *(f"{s:.5f}" for s in scores + [sum(scores)]))
        if suite in PERF:
            total += sum(scores)
    print(f"performance {total:.5f}")
    if args.json:
        with args.json.open("x") as output:
            json.dump(results, output, allow_nan=False)


if __name__ == "__main__":
    main()
