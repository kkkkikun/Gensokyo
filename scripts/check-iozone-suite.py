#!/usr/bin/env python3
"""Check actual measurements in the official eight-section Iozone script."""

import argparse
import json
import re
from pathlib import Path

from resource_accounting import namespace_heap_verified


SECTIONS = (
    ("automatic", "-a -r 1k -s 4m", ()),
    ("throughput write/read", "-t 4 -i 0 -i 1 -r 1k -s 1m",
     ("initial writers", "rewriters", "readers", "re-readers")),
    ("throughput random-read", "-t 4 -i 0 -i 2 -r 1k -s 1m",
     ("initial writers", "rewriters", "random readers", "random writers")),
    ("throughput read-backwards", "-t 4 -i 0 -i 3 -r 1k -s 1m",
     ("initial writers", "rewriters", "reverse readers")),
    ("throughput stride-read", "-t 4 -i 0 -i 5 -r 1k -s 1m",
     ("initial writers", "rewriters", "stride readers")),
    ("throughput fwrite/fread", "-t 4 -i 6 -i 7 -r 1k -s 1m", ("fwriters", "freaders")),
    ("throughput pwrite/pread", "-t 4 -i 9 -i 10 -r 1k -s 1m",
     ("pwrite writers", "pread readers")),
    ("throughtput pwritev/preadv", "-t 4 -i 11 -i 12 -r 1k -s 1m", ()),
)
THROUGHPUT = re.compile(
    r"^[ \t]*(Children see|Parent sees) throughput for\s+4\s+([\w -]+?)"
    r"\s*=\s*(\d+(?:\.\d+)?) kB/sec[ \t]*$", re.M,
)


def check_group(text: str, flavor: str) -> dict:
    errors = []
    start = f"#### OS COMP TEST GROUP START iozone-{flavor} ####"
    end = f"#### OS COMP TEST GROUP END iozone-{flavor} ####"
    if text.count(start) != 1 or text.count(end) != 1 or text.index(start) >= text.index(end):
        errors.append("missing or unordered group markers")
    group = text.partition(start)[2].partition(end)[0]
    titles = list(re.finditer(r"^iozone (.+) measurements$", group, re.M))
    if [title[1] for title in titles] != [section[0] for section in SECTIONS]:
        errors.append("missing or unordered section titles")

    sections = {}
    for index, title in enumerate(titles):
        name = title[1]
        end_offset = titles[index + 1].start() if index + 1 < len(titles) else len(group)
        section = group[title.end():end_offset]
        spec = next((item for item in SECTIONS if item[0] == name), None)
        if spec is None or name in sections:
            continue
        _, arguments, labels = spec
        problems = []
        unavailable = bool(re.search(
            r"^[ 	]*Selected test not available on the version\.[ 	]*$", section, re.M
        ))
        if unavailable:
            problems.append("selected test unavailable in the original binary")
        commands = re.findall(r"^[ \t]*Command line used: (?:\S*/)?iozone (.+)$", section, re.M)
        if commands != [arguments]:
            problems.append(f"unexpected command line: {commands}")
        if section.count("iozone test complete.") != 1:
            problems.append("missing test completion")
        auto_row = None
        metrics = {}
        if name == "automatic":
            rows = re.findall(r"^[ \t]*4096[ \t]+1((?:[ \t]+\d+){13})[ \t]*$", section, re.M)
            if len(rows) == 1:
                auto_row = [int(value) for value in rows[0].split()]
            if auto_row is None or not all(auto_row):
                problems.append("missing complete positive 4096 KiB / 1 KiB row")
        else:
            if section.count("Throughput test with 4 processes") != 1:
                problems.append("missing four-process heading")
            for reporter, measurement, value in THROUGHPUT.findall(section):
                key = f"{reporter}: {measurement}"
                if key in metrics:
                    problems.append(f"duplicate measurement: {key}")
                metrics[key] = float(value)
            for reporter in ("Children see", "Parent sees"):
                if name == "throughtput pwritev/preadv":
                    for operation in ("pwritev", "preadv"):
                        if not any(key.startswith(f"{reporter}: ") and operation in key and value > 0
                                   for key, value in metrics.items()):
                            problems.append(f"missing {reporter} positive {operation} throughput")
                for label in labels:
                    if metrics.get(f"{reporter}: {label}", 0) <= 0:
                        problems.append(f"missing {reporter} positive {label} throughput")
        sections[name] = {
            "automatic_kib_per_second": auto_row,
            "throughput_kib_per_second": metrics,
            "reported_unavailable": unavailable,
            "errors": problems,
        }
    suffix = text.partition(end)[2]
    if not re.search(rf"^Gensokyo: disk suite result: /{flavor}/busybox: exited=0$", suffix, re.M):
        errors.append("outer shell did not report exit 0 after the end marker")
    if "Gensokyo: PANIC:" in text or "Gensokyo: TRAP " in text:
        errors.append("kernel panic or trap")
    if re.findall(r"^Gensokyo: user elf: unsupported syscalls count=(\d+) first=\d+ last=\d+$",
                  text, re.M) != ["0"]:
        errors.append("unexpected syscall audit")
    if not namespace_heap_verified(text) or not re.search(
        r"^Gensokyo: root namespace frames released: free=(\d+)->\1 balanced=true$", text, re.M
    ):
        errors.append("namespace resource accounting failed")
    if re.findall(r"^Gensokyo: user elf: live processes after the run: (\d+)$", text, re.M) != ["0"]:
        errors.append("unexpected process accounting")
    return {"flavor": flavor, "sections": sections, "errors": errors}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("flavor", choices=("musl", "glibc"))
    parser.add_argument("log", type=Path)
    parser.add_argument("summary", type=Path)
    args = parser.parse_args()
    summary = check_group(args.log.read_text(errors="replace"), args.flavor)
    args.summary.write_text(json.dumps(summary, indent=2) + "\n")
    passed = sum(not section["errors"] for section in summary["sections"].values())
    print(f"iozone {args.flavor}: {passed}/{len(SECTIONS)} measurement sections passed")
    for error in summary["errors"]:
        print(error)
    for name, section in summary["sections"].items():
        for error in section["errors"]:
            print(f"{name}: {error}")
    return int(bool(summary["errors"]) or passed != len(SECTIONS))


if __name__ == "__main__":
    raise SystemExit(main())
