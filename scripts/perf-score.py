#!/usr/bin/env python3
"""Offline performance metric extractor and A/B regression comparator.

Parses serial logs produced by Gensokyo's official-disk performance suites
(lmbench, iozone, libcbench, iperf, netperf, cyclictest) across both
architectures (riscv64, loongarch64) and both C libraries (musl, glibc).

Outputs:
  - Per-column raw metric tables and JSON snapshots
  - A/B sub-metric speedup ratios (with multi-round median aggregation)
  - Automatic regression alerts for any sub-metric degrading beyond threshold
  - Official-weight-aligned Weighted Perf Index (offline proxy, NOT official score)
"""

from __future__ import annotations

import argparse
import json
import math
import re
import statistics
import sys
from pathlib import Path
from typing import Any

# Approximate official scoreboard point shares across the 6 performance suites
# (derived from observed Gensokyo official scoreboards: lmbench ~190, iozone ~135,
# libcbench ~125, iperf ~30, netperf ~30, cyclictest ~15; total ~525 pts).
# Used ONLY to compute an offline weighted proxy index for A/B directionality.
SUITE_WEIGHTS: dict[str, float] = {
    "lmbench": 190.0,
    "iozone": 135.0,
    "libcbench": 125.0,
    "iperf": 30.0,
    "netperf": 30.0,
    "cyclictest": 15.0,
}

# Approximate performance-sensitive bonus pool per suite (excluding fixed
# pass-threshold base points). Used for a conservative offline proxy delta.
SUITE_BONUS_WEIGHTS: dict[str, float] = {
    "lmbench": 60.0,
    "iozone": 45.0,
    "libcbench": 45.0,
    "iperf": 10.0,
    "netperf": 12.0,
    "cyclictest": 6.0,
}

ALL_SUITES = ("lmbench", "iozone", "libcbench", "iperf", "netperf", "cyclictest")
COLUMNS = ("glibc-la", "glibc-rv", "musl-la", "musl-rv")

# Metric direction: True = higher is better, False = lower is better.
HIGHER_BETTER = True
LOWER_BETTER = False


def normalize_col(arch: str, flavor: str) -> str:
    short = "rv" if arch in ("rv", "riscv64") else "la"
    return f"{flavor}-{short}"


def _extract_group(text: str, prefix: str, flavor: str) -> str:
    """Use raw excerpts only when the log has no group markers at all."""
    start = f"#### OS COMP TEST GROUP START {prefix}-{flavor} ####"
    end = f"#### OS COMP TEST GROUP END {prefix}-{flavor} ####"
    if "#### OS COMP TEST GROUP " not in text:
        return text
    body, marker, _ = text.partition(start)[2].partition(end)
    return body if marker and "#### OS COMP TEST GROUP " not in body else ""


def parse_lmbench(text: str, flavor: str) -> dict[str, tuple[float, bool, str]]:
    """Parse lmbench serial output into {metric: (value, higher_better, unit)}."""
    section = _extract_group(text, "lmbench", flavor)
    metrics: dict[str, tuple[float, bool, str]] = {}

    latency_patterns = [
        ("simple_syscall", r"Simple syscall:\s*([\d.]+)\s*microseconds"),
        ("simple_read", r"Simple read:\s*([\d.]+)\s*microseconds"),
        ("simple_write", r"Simple write:\s*([\d.]+)\s*microseconds"),
        ("simple_stat", r"Simple stat:\s*([\d.]+)\s*microseconds"),
        ("simple_fstat", r"Simple fstat:\s*([\d.]+)\s*microseconds"),
        ("simple_open_close", r"Simple open/close:\s*([\d.]+)\s*microseconds"),
        ("select_100_fd", r"Select on 100 fd's:\s*([\d.]+)\s*microseconds"),
        ("sig_install", r"Signal handler installation:\s*([\d.]+)\s*microseconds"),
        ("sig_overhead", r"Signal handler overhead:\s*([\d.]+)\s*microseconds"),
        ("prot_fault", r"Protection fault:\s*([\d.]+)\s*microseconds"),
        ("pipe_latency", r"Pipe latency:\s*([\d.]+)\s*microseconds"),
        ("fork_exit", r"Process fork\+exit:\s*([\d.]+)\s*microseconds"),
        ("fork_execve", r"Process fork\+execve:\s*([\d.]+)\s*microseconds"),
        ("fork_sh", r"Process fork\+/bin/sh -c:\s*([\d.]+)\s*microseconds"),
        ("pagefault", r"Pagefaults on /var/tmp/\S+:\s*([\d.]+)\s*microseconds"),
    ]
    for key, pat in latency_patterns:
        m = re.search(pat, section)
        if m:
            val = float(m.group(1))
            if val > 0:
                metrics[key] = (val, LOWER_BETTER, "us")

    bw_patterns = [
        ("pipe_bw", r"Pipe bandwidth:\s*([\d.]+)\s*MB/sec", "MB/s"),
        ("file_write_bw", r"File /var/tmp/\S+ write bandwidth:\s*([\d.]+)\s*KB/sec", "KB/s"),
    ]
    for key, pat, unit in bw_patterns:
        m = re.search(pat, section)
        if m:
            val = float(m.group(1))
            if val > 0:
                metrics[key] = (val, HIGHER_BETTER, unit)

    # lat_mmap 512k appears between Pagefaults and file system latency.
    mmap_m = re.search(
        r"Pagefaults on /var/tmp/\S+:[^\n]*\n\s*0\.524288\s+([\d.]+)\b",
        section,
    )
    if mmap_m:
        val = float(mmap_m.group(1))
        if val > 0:
            metrics["lat_mmap_512k"] = (val, LOWER_BETTER, "us")

    # lat_fs 0k/1k/4k/10k create & delete ops/sec.
    fs_sec = section.partition("file system latency")[2].partition("Bandwidth measurements")[0]
    for fs_m in re.finditer(r"^[ \t]*(0k|1k|4k|10k)[ \t]+\d+[ \t]+([\d.]+)[ \t]+([\d.]+)[ \t]*$", fs_sec, re.M):
        sz, cr, dl = fs_m.group(1), float(fs_m.group(2)), float(fs_m.group(3))
        if cr > 0:
            metrics[f"lat_fs_{sz}_create"] = (cr, HIGHER_BETTER, "ops/s")
        if dl > 0:
            metrics[f"lat_fs_{sz}_delete"] = (dl, HIGHER_BETTER, "ops/s")

    # bw_file_rd (io_only, open2close) and bw_mmap_rd (mmap_only, open2close).
    bw_sec = section.partition("Bandwidth measurements")[2].partition("context switch overhead")[0]
    bw_rows = [float(v) for v in re.findall(r"^[ \t]*0\.524288[ \t]+([\d.]+)[ \t]*$", bw_sec, re.M)]
    bw_names = (
        "bw_file_rd_io_only",
        "bw_file_rd_open2close",
        "bw_mmap_rd_mmap_only",
        "bw_mmap_rd_open2close",
    )
    if len(bw_rows) == 4:
        for name, val in zip(bw_names, bw_rows):
            if val > 0:
                metrics[name] = (val, HIGHER_BETTER, "MB/s")

    # Context switch overhead table: "size=0k ovr=... or "size=32k ovr=...
    for ctx_m in re.finditer(r'"size=(\d+k)\s+ovr=[\d.]+\s*\n((?:\s*\d+\s+[\d.]+\s*\n)+)', section):
        size_tag = ctx_m.group(1)
        for row in ctx_m.group(2).strip().splitlines():
            parts = row.split()
            if len(parts) == 2:
                procs, val = parts[0], float(parts[1])
                if val > 0:
                    metrics[f"lat_ctx_{size_tag}_{procs}p"] = (val, LOWER_BETTER, "us")

    return metrics


def parse_iozone(text: str, flavor: str) -> dict[str, tuple[float, bool, str]]:
    """Parse iozone automatic + 4-process throughput measurements."""
    section = _extract_group(text, "iozone", flavor)
    metrics: dict[str, tuple[float, bool, str]] = {}

    auto_cols = (
        "auto_write", "auto_rewrite", "auto_read", "auto_reread",
        "auto_rand_read", "auto_rand_write", "auto_bkwd_read",
        "auto_record_rewrite", "auto_stride_read", "auto_fwrite",
        "auto_frewrite", "auto_fread", "auto_freread",
    )
    auto_m = re.search(r"^[ \t]*4096[ \t]+1((?:[ \t]+\d+){13})[ \t]*$", section, re.M)
    if auto_m:
        vals = [float(v) for v in auto_m.group(1).split()]
        for name, val in zip(auto_cols, vals):
            if val > 0:
                metrics[name] = (val, HIGHER_BETTER, "KB/s")

    # Parse 4-process sections by heading to avoid colliding repeated initial writers/rewriters.
    titles = list(re.finditer(r"^iozone (.+) measurements$", section, re.M))
    tp_re = re.compile(
        r"^[ \t]*Children see throughput for\s+4\s+([\w -]+?)\s*=\s*(\d+(?:\.\d+)?) kB/sec[ \t]*$",
        re.M,
    )
    wanted_by_section = {
        "throughput write/read": {
            "initial writers": "t4_initial_writers",
            "rewriters": "t4_rewriters",
            "readers": "t4_readers",
            "re-readers": "t4_rereaders",
        },
        "throughput random-read": {
            "random readers": "t4_random_readers",
            "random writers": "t4_random_writers",
        },
        "throughput read-backwards": {
            "reverse readers": "t4_reverse_readers",
        },
        "throughput stride-read": {
            "stride readers": "t4_stride_readers",
        },
        "throughput fwrite/fread": {
            "fwriters": "t4_fwriters",
            "freaders": "t4_freaders",
        },
        "throughput pwrite/pread": {
            "pwrite writers": "t4_pwrite_writers",
            "pread readers": "t4_pread_readers",
        },
    }
    for idx, title in enumerate(titles):
        sec_name = title.group(1).strip()
        mapping = wanted_by_section.get(sec_name)
        if not mapping:
            continue
        end_pos = titles[idx + 1].start() if idx + 1 < len(titles) else len(section)
        body = section[title.end():end_pos]
        for label, val_s in tp_re.findall(body):
            key = mapping.get(label.strip())
            if key:
                val = float(val_s)
                if val > 0:
                    metrics[key] = (val, HIGHER_BETTER, "KB/s")

    return metrics


def parse_libcbench(text: str, flavor: str) -> dict[str, tuple[float, bool, str]]:
    """Parse libc-bench timing lines."""
    section = _extract_group(text, "libcbench", flavor)
    metrics: dict[str, tuple[float, bool, str]] = {}
    total = 0.0
    for m in re.finditer(r"^(b_\w+)[ \t]*\((.*)\)[ \t]*\n\s*time:\s*([\d.]+)", section, re.M):
        name, arg, val = m.group(1), m.group(2), float(m.group(3))
        # strstr and regex cases share a symbol but have different workloads.
        if arg != "0":
            name += f"({arg})"
        if val > 0:
            metrics[name] = (val, LOWER_BETTER, "s")
            total += val
    if total > 0:
        metrics["total_time"] = (total, LOWER_BETTER, "s")
    return metrics


def _to_mbps(value: float, unit: str) -> float:
    u = unit.lower()
    if u.startswith("g"):
        return value * 1000.0
    if u.startswith("m"):
        return value
    if u.startswith("k"):
        return value / 1000.0
    return value / 1_000_000.0


def parse_iperf(text: str, flavor: str) -> dict[str, tuple[float, bool, str]]:
    """Parse iperf3 6 test blocks into Mbits/sec."""
    section = _extract_group(text, "iperf", flavor)
    metrics: dict[str, tuple[float, bool, str]] = {}
    cases = ("BASIC_UDP", "BASIC_TCP", "PARALLEL_UDP", "PARALLEL_TCP", "REVERSE_UDP", "REVERSE_TCP")
    rate_re = re.compile(r"([\d.]+)\s+([GMK]?bits/sec).*?(sender|receiver)\s*$")
    for name in cases:
        m = re.search(
            rf"====== iperf {name} begin ======(.*?)====== iperf {name} end: success ======",
            section,
            re.S,
        )
        if not m:
            continue
        body = m.group(1)
        is_parallel = name.startswith("PARALLEL_")
        receiver_val = None
        sender_val = None
        for line in body.splitlines():
            if is_parallel and "[SUM]" not in line:
                continue
            rm = rate_re.search(line)
            if rm:
                mbps = _to_mbps(float(rm.group(1)), rm.group(2))
                if rm.group(3) == "receiver":
                    receiver_val = mbps
                else:
                    sender_val = mbps
        chosen = receiver_val if receiver_val is not None else sender_val
        if chosen is not None and chosen > 0:
            metrics[name.lower()] = (chosen, HIGHER_BETTER, "Mbps")
    return metrics


def parse_netperf(text: str, flavor: str) -> dict[str, tuple[float, bool, str]]:
    """Parse netperf 5 test blocks."""
    section = _extract_group(text, "netperf", flavor)
    metrics: dict[str, tuple[float, bool, str]] = {}
    cases = (
        ("UDP_STREAM", "Mbps"),
        ("TCP_STREAM", "Mbps"),
        ("UDP_RR", "trans/s"),
        ("TCP_RR", "trans/s"),
        ("TCP_CRR", "trans/s"),
    )
    for name, unit in cases:
        m = re.search(
            rf"====== netperf {name} begin ======(.*?)====== netperf {name} end: success ======",
            section,
            re.S,
        )
        if not m:
            continue
        body = m.group(1)
        val = None
        if name == "UDP_STREAM":
            # Two data rows: local (6 cols) and remote (4 cols); prefer remote receiver throughput.
            rows = re.findall(r"^\s*\d+\s+(?:\d+\s+)?[\d.]+\s+\d+\s+(?:\d+\s+)?([\d.]+)\s*$", body, re.M)
            if rows:
                val = float(rows[-1])
        elif name == "TCP_STREAM":
            rows = re.findall(r"^\s*\d+\s+\d+\s+\d+\s+[\d.]+\s+([\d.]+)\s*$", body, re.M)
            if rows:
                val = float(rows[-1])
        else:
            rows = re.findall(r"^\s*\d+\s+\d+\s+\d+\s+\d+\s+[\d.]+\s+([\d.]+)\s*$", body, re.M)
            if rows:
                val = float(rows[-1])
        if val is not None and val > 0:
            metrics[name.lower()] = (val, HIGHER_BETTER, unit)
    return metrics


def parse_cyclictest(text: str, flavor: str) -> dict[str, tuple[float, bool, str]]:
    """Parse cyclictest 4 stages (mean Avg and worst Max across active threads)."""
    section = _extract_group(text, "cyclictest", flavor)
    metrics: dict[str, tuple[float, bool, str]] = {}
    t_re = re.compile(
        r"^T:\s*(\d+)\s*\([^)]*\)\s*P:\s*\d+\s+I:\s*\d+\s+C:\s*(\d+)\s+"
        r"Min:\s*(\d+)\s+Act:\s*\d+\s+Avg:\s*(\d+)\s+Max:\s*(\d+)",
        re.M,
    )
    for stage in ("NO_STRESS_P1", "NO_STRESS_P8", "STRESS_P1", "STRESS_P8"):
        m = re.search(
            rf"====== cyclictest {stage} begin ======(.*?)====== cyclictest {stage} end: success ======",
            section,
            re.S,
        )
        if not m:
            continue
        avgs = []
        maxs = []
        active = 0
        for tid, count_s, _min_s, avg_s, max_s in t_re.findall(m.group(1)):
            if int(count_s) > 0:
                active += 1
                avgs.append(float(avg_s))
                maxs.append(float(max_s))
        if active > 0:
            low = stage.lower()
            metrics[f"{low}_avg"] = (sum(avgs) / len(avgs), LOWER_BETTER, "us")
            metrics[f"{low}_max"] = (max(maxs), LOWER_BETTER, "us")
            metrics[f"{low}_active_threads"] = (float(active), HIGHER_BETTER, "threads")
    return metrics


PARSERS = {
    "lmbench": parse_lmbench,
    "iozone": parse_iozone,
    "libcbench": parse_libcbench,
    "iperf": parse_iperf,
    "netperf": parse_netperf,
    "cyclictest": parse_cyclictest,
}


def detect_arch_flavor(path: Path, text: str) -> tuple[str | None, str | None]:
    """Infer (arch, flavor) from filename, parent directories, or serial log content."""
    full = path.as_posix().lower()
    arch = None
    if "loongarch64" in full or "-la." in full or "_la" in full or "/la/" in full or "kernel-la" in text:
        arch = "loongarch64"
    elif "riscv64" in full or "-rv." in full or "_rv" in full or "/rv/" in full or "kernel-rv" in text:
        arch = "riscv64"

    flavor = None
    stem = path.name.lower()
    if "glibc" in stem:
        flavor = "glibc"
    elif "musl" in stem:
        flavor = "musl"
    return arch, flavor


def load_serial_logs(paths: list[Path], suites: tuple[str, ...] = ALL_SUITES) -> dict[str, dict[str, dict[str, list[tuple[float, bool, str]]]]]:
    """Scan files or directories and return {suite: {col: {metric: [(val, hb, unit), ...]}}}."""
    files: list[Path] = []
    for p in paths:
        if p.is_file():
            files.append(p)
        elif p.is_dir():
            serial = sorted(p.rglob("*.serial.log"))
            files.extend(serial)
            # Also support ci-evidence / default-entry serial logs (*.log) if no *.serial.log found
            if not serial:
                for f in sorted(p.rglob("*.log")):
                    if f.name != "task.log":
                        files.append(f)

    data: dict[str, dict[str, dict[str, list[tuple[float, bool, str]]]]] = {s: {} for s in suites}
    for f in files:
        text = f.read_text(encoding="utf-8", errors="ignore")
        arch, flavor = detect_arch_flavor(f, text)
        if not arch:
            continue
        flavors = [flavor] if flavor else ["musl", "glibc"]
        for fl in flavors:
            col = normalize_col(arch, fl)
            for suite in suites:
                parsed = PARSERS[suite](text, fl)
                if not parsed:
                    continue
                col_map = data[suite].setdefault(col, {})
                for k, v in parsed.items():
                    col_map.setdefault(k, []).append(v)
    return data


def aggregate_median(raw: dict[str, dict[str, dict[str, list[tuple[float, bool, str]]]]]) -> dict[str, dict[str, dict[str, dict[str, Any]]]]:
    """Collapse multi-round samples into median values."""
    out: dict[str, dict[str, dict[str, dict[str, Any]]]] = {}
    for suite, cols in raw.items():
        if not cols:
            continue
        out[suite] = {}
        for col, metrics in cols.items():
            out[suite][col] = {}
            for k, samples in metrics.items():
                vals = [s[0] for s in samples]
                hb, unit = samples[0][1], samples[0][2]
                out[suite][col][k] = {
                    "value": statistics.median(vals),
                    "samples": vals,
                    "higher_better": hb,
                    "unit": unit,
                }
    return out


def load_snapshot(inputs: list[Path], suites: tuple[str, ...]) -> dict[str, Any]:
    if len(inputs) == 1 and inputs[0].is_file() and inputs[0].suffix == ".json":
        return json.loads(inputs[0].read_text(encoding="utf-8"))
    raw = load_serial_logs(inputs, suites)
    return aggregate_median(raw)


def geomean(values: list[float]) -> float:
    pos = [v for v in values if v > 0]
    if not pos:
        return 1.0
    return math.exp(sum(math.log(v) for v in pos) / len(pos))


def compare_snapshots(
    base: dict[str, Any],
    cand: dict[str, Any],
    regress_threshold_pct: float = 5.0,
) -> dict[str, Any]:
    """Compare baseline vs candidate snapshots and compute ratios, regressions, and weighted index."""
    suite_summaries: dict[str, Any] = {}
    regressions: list[dict[str, Any]] = []
    improvements: list[dict[str, Any]] = []

    missing = []
    for suite in ALL_SUITES:
        b_suite = base.get(suite, {})
        c_suite = cand.get(suite, {})
        for col, metrics in b_suite.items():
            for metric in metrics.keys() - c_suite.get(col, {}).keys():
                missing.append(f"{suite}/{col}/{metric}")
        common_cols = [c for c in COLUMNS if c in b_suite and c in c_suite]
        if not common_cols:
            continue
        col_ratios: dict[str, float] = {}
        col_details: dict[str, dict[str, Any]] = {}
        for col in common_cols:
            b_col = b_suite[col]
            c_col = c_suite[col]
            ratios: list[float] = []
            lat_ctx_ratios: list[float] = []
            details: dict[str, Any] = {}
            for metric, b_info in b_col.items():
                if metric not in c_col:
                    continue
                c_info = c_col[metric]
                b_val = float(b_info["value"])
                c_val = float(c_info["value"])
                hb = bool(b_info["higher_better"])
                unit = b_info.get("unit", "")
                if b_val <= 0 or c_val <= 0:
                    continue
                speedup = (c_val / b_val) if hb else (b_val / c_val)
                pct = (speedup - 1.0) * 100.0
                # Exclude summary-only duplicate metrics (libcbench total_time, active_threads) from geomean.
                # Collapse the 8 lmbench lat_ctx_* tiers into one grouped entry so ctx switch does not
                # dominate a third of lmbench's geomean.
                if metric != "total_time" and not metric.endswith("_active_threads"):
                    if suite == "lmbench" and metric.startswith("lat_ctx_"):
                        lat_ctx_ratios.append(speedup)
                    else:
                        ratios.append(speedup)
                entry = {
                    "base": b_val,
                    "cand": c_val,
                    "unit": unit,
                    "higher_better": hb,
                    "speedup": speedup,
                    "delta_pct": pct,
                }
                details[metric] = entry
                if pct <= -regress_threshold_pct:
                    regressions.append({"suite": suite, "col": col, "metric": metric, **entry})
                elif pct >= regress_threshold_pct:
                    improvements.append({"suite": suite, "col": col, "metric": metric, **entry})
            if lat_ctx_ratios:
                ratios.append(geomean(lat_ctx_ratios))
            col_ratios[col] = geomean(ratios)
            col_details[col] = details
        suite_geomean = geomean(list(col_ratios.values()))
        suite_summaries[suite] = {
            "geomean_speedup": suite_geomean,
            "delta_pct": (suite_geomean - 1.0) * 100.0,
            "weight": SUITE_WEIGHTS[suite],
            "columns": col_ratios,
            "details": col_details,
        }

    # Weighted Perf Index (baseline = 100.0, weighted by official scoreboard suite shares).
    total_weight = sum(s["weight"] for s in suite_summaries.values())
    if total_weight > 0:
        weighted_index = 100.0 * sum(
            s["weight"] * s["geomean_speedup"] for s in suite_summaries.values()
        ) / total_weight
        # Conservative offline bonus-pool point-delta proxy: clamps per-suite
        # speedup contribution to [0.5x, 2.0x] and scales only the bonus pool.
        est_delta_pts = sum(
            SUITE_BONUS_WEIGHTS[suite] * (min(max(s["geomean_speedup"], 0.5), 2.0) - 1.0)
            for suite, s in suite_summaries.items()
        )
    else:
        weighted_index = 100.0
        est_delta_pts = 0.0

    regressions.sort(key=lambda r: r["delta_pct"])
    improvements.sort(key=lambda r: r["delta_pct"], reverse=True)
    return {
        "missing": sorted(missing),
        "weighted_perf_index": weighted_index,
        "weighted_delta_pct": weighted_index - 100.0,
        "offline_proxy_delta_pts": est_delta_pts,
        "regress_threshold_pct": regress_threshold_pct,
        "suites": suite_summaries,
        "regressions": regressions,
        "improvements": improvements,
    }


def markdown_metric(name: str) -> str:
    # libcbench regex arguments contain literal Markdown cell separators.
    return name.replace("|", r"\|")


def format_markdown_report(diff: dict[str, Any], base_label: str, cand_label: str) -> str:
    lines: list[str] = []
    lines.append(f"# Perf A/B Report: `{base_label}` -> `{cand_label}`")
    lines.append("")
    lines.append(
        f"- **Weighted Perf Index** (baseline=100.0): **{diff['weighted_perf_index']:.2f}** "
        f"({diff['weighted_delta_pct']:+.2f}%)"
    )
    lines.append("- Offline ratios only. No official score conversion is known.")
    major_gains = sum(1 for r in diff["improvements"] if r["delta_pct"] >= 30.0)
    lines.append(
        f"- **Regressions (<= -{diff['regress_threshold_pct']:.1f}%)**: **{len(diff['regressions'])}** | "
        f"**Improvements (>= +{diff['regress_threshold_pct']:.1f}%)**: **{len(diff['improvements'])}** "
        f"(**>= +30%**: **{major_gains}**)"
    )
    lines.append("")
    lines.append("## Suite Summary (Geomean Speedup; >1.000x = faster)")
    lines.append("")
    lines.append("| Suite | Weight | Overall | glibc-la | glibc-rv | musl-la | musl-rv |")
    lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for suite, info in diff["suites"].items():
        row = [
            f"`{suite}`",
            f"{info['weight']:.0f}",
            f"**{info['geomean_speedup']:.3f}x ({info['delta_pct']:+.1f}%)**",
        ]
        for col in COLUMNS:
            if col in info["columns"]:
                r = info["columns"][col]
                row.append(f"{r:.3f}x ({(r - 1.0) * 100.0:+.1f}%)")
            else:
                row.append("-")
        lines.append("| " + " | ".join(row) + " |")

    if diff["regressions"]:
        lines.append("")
        lines.append(f"## Regressions (<= -{diff['regress_threshold_pct']:.1f}%)")
        lines.append("")
        lines.append("| Suite | Col | Metric | Base | Cand | Speedup |")
        lines.append("| --- | --- | --- | ---: | ---: | ---: |")
        for r in diff["regressions"][:40]:
            lines.append(
                f"| `{r['suite']}` | `{r['col']}` | `{markdown_metric(r['metric'])}` | "
                f"{r['base']:.2f} {r['unit']} | {r['cand']:.2f} {r['unit']} | "
                f"**{r['delta_pct']:+.1f}%** |"
            )

    if diff["improvements"]:
        lines.append("")
        lines.append(f"## Top Improvements (>= +{diff['regress_threshold_pct']:.1f}%)")
        lines.append("")
        lines.append("| Suite | Col | Metric | Base | Cand | Speedup |")
        lines.append("| --- | --- | --- | ---: | ---: | ---: |")
        for r in diff["improvements"][:25]:
            lines.append(
                f"| `{r['suite']}` | `{r['col']}` | `{markdown_metric(r['metric'])}` | "
                f"{r['base']:.2f} {r['unit']} | {r['cand']:.2f} {r['unit']} | "
                f"**{r['delta_pct']:+.1f}%** |"
            )
    return "\n".join(lines) + "\n"


def format_single_summary(snap: dict[str, Any]) -> str:
    lines = ["# Perf Snapshot Summary", ""]
    for suite in ALL_SUITES:
        if suite not in snap:
            continue
        lines.append(f"## {suite}")
        cols = [c for c in COLUMNS if c in snap[suite]]
        metrics = sorted({m for c in cols for m in snap[suite][c]})
        lines.append("| Metric | Unit | " + " | ".join(cols) + " |")
        lines.append("| --- | --- | " + " | ".join(["---:"] * len(cols)) + " |")
        for m in metrics:
            unit = next(snap[suite][c][m]["unit"] for c in cols if m in snap[suite][c])
            vals = [
                f"{snap[suite][c][m]['value']:.2f}" if m in snap[suite][c] else "-"
                for c in cols
            ]
            lines.append(f"| `{markdown_metric(m)}` | {unit} | " + " | ".join(vals) + " |")
        lines.append("")
    return "\n".join(lines)


def check_coverage(snapshot: dict, suites: tuple[str, ...], archs: list[str], rounds: int) -> list[str]:
    """Require complete repeated measurements for the fixed pre-20250615 plans."""
    # Count includes libcbench total_time and cyclictest thread counts.
    counts = {"lmbench": 25, "iozone": 25, "libcbench": 28, "netperf": 5, "iperf": 6, "cyclictest": 12}
    issues = []
    for suite in suites:
        for arch in archs:
            for flavor in ("glibc", "musl"):
                col = normalize_col(arch, flavor)
                metrics = snapshot.get(suite, {}).get(col, {})
                prefix = f"{suite}/{col}"
                if not metrics and prefix == "cyclictest/musl-la":
                    # No latency samples from the shipped libc's ENOSYS stub.
                    continue
                if len(metrics) != counts[suite]:
                    issues.append(f"{prefix} ({len(metrics)}/{counts[suite]} metrics)")
                for name, metric in metrics.items():
                    samples = metric["samples"]
                    if len(samples) != rounds or any(v <= 0 or not math.isfinite(v) for v in samples):
                        issues.append(f"{prefix}/{name} (invalid or missing samples)")
                    if name.endswith("_active_threads"):
                        expected = 8 if "_p8_" in name else 1
                        if any(n != expected for n in samples):
                            issues.append(f"{prefix}/{name} (inactive threads)")
    return issues


def scoreboard(data: dict[str, Any]) -> str:
    """Compare only recorded official results. Never fill holes from another run."""
    def points(x: Any) -> float:
        if type(x) not in (float, int) or not math.isfinite(x) or x < 0:
            raise ValueError(f"invalid score: {x!r}")
        return x

    def columns(row: Any) -> list[float]:
        if not isinstance(row, list) or len(row) != len(COLUMNS):
            raise ValueError(f"expected four columns: {row!r}")
        return list(map(points, row))

    def fmt(x: float | None) -> str:
        return "—" if x is None else f"{x:.2f}"

    ref, targets = data["reference"], data["targets"]
    if tuple(data["columns"]) != COLUMNS or set(ref) != set(ALL_SUITES) or ref.keys() != targets.keys():
        raise ValueError("unexpected suites or column order")
    goal = 2094 + sum(map(points, targets.values()))
    tenth = data.get("tenth")
    lines = ["# 官网成绩对照", "", f"冲刺目标 {goal:.2f}，第十名加 10 分的目标 {fmt(None if tenth is None else points(tenth) + 10)}。",
             "空白数据用 — 标出。差额为参考分减本队分，负值表示本队领先。", "",
             "| 榜首参考 | " + " | ".join(COLUMNS) + " | 合计 | 目标 |",
             "|---|---:|---:|---:|---:|---:|---:|"]
    for suite, row in ref.items():
        values = columns(row)
        lines.append(f"| {suite} | " + " | ".join(map(fmt, values + [sum(values), targets[suite]])) + " |")
    lines.append(f"\n榜首六项合计 {sum(map(sum, ref.values())):.2f}。")
    for run in data["runs"]:
        total, functional, scores = run["total"], run["functional"], run["scores"]
        if scores.keys() - ref.keys():
            raise ValueError("unknown suite")
        perf = None if total is None or functional is None else points(total) - points(functional)
        if total is not None:
            points(total)
        if functional is not None and points(functional) > 2094:
            raise ValueError("functional score exceeds 2094")
        lines.extend(["", f"## {run['version']}", "",
                      f"总分 {fmt(total)}，功能 {fmt(functional)}，性能 {fmt(perf)}，距冲刺目标 {fmt(None if total is None else goal - total)}。",
                      "", "| 套件 | 本队 | 参考差额 | 目标差额 | " + " | ".join(c + " 差额" for c in COLUMNS) + " |",
                      "|---|---:|---:|---:|---:|---:|---:|---:|"])
        known = []
        for suite, row in ref.items():
            ours = scores.get(suite)
            gaps = [None] * 4
            if isinstance(ours, list):
                values = columns(ours)
                gaps = [a - b for a, b in zip(row, values)]
                ours = sum(values)
            if ours is not None:
                known.append(points(ours))
            fields = [ours, None if ours is None else sum(row) - ours,
                      None if ours is None else targets[suite] - ours, *gaps]
            lines.append(f"| {suite} | " + " | ".join(map(fmt, fields)) + " |")
        # Four columns per suite may have been transcribed to hundredths.
        if perf is not None and (sum(known) > perf + .13 or
                                 (len(known) == len(ref) and abs(sum(known) - perf) > .13)):
            raise ValueError(f"inconsistent totals for {run['version']}")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", nargs="+", type=Path, help="Single run dir(s) or JSON snapshot")
    parser.add_argument("--base", nargs="+", type=Path, help="Baseline dir(s) or JSON snapshot")
    parser.add_argument("--cand", nargs="+", type=Path, help="Candidate dir(s) or JSON snapshot")
    parser.add_argument("--base-label", default="baseline")
    parser.add_argument("--cand-label", default="candidate")
    parser.add_argument("--suites", default=",".join(ALL_SUITES), help="Comma-separated suite list")
    parser.add_argument("--regress-threshold", type=float, default=5.0, help="Regression alert pct")
    parser.add_argument("--fail-on-regression", action="store_true", help="Exit 1 if any suite drops beyond threshold")
    parser.add_argument("--json-out", type=Path, help="Write JSON report/snapshot")
    parser.add_argument("--md-out", type=Path, help="Write Markdown report")
    parser.add_argument("--expect-rounds", type=int, choices=range(1, 6))
    parser.add_argument("--expect-archs", nargs="+", choices=("riscv64", "loongarch64"))
    parser.add_argument("--scoreboard", nargs="?", type=Path,
                        const=Path(__file__).resolve().parents[1] / "docs/performance-scores.json",
                        help="Report recorded official scores separately from log-based A/B")
    args = parser.parse_args()
    if (args.expect_rounds or args.expect_archs) and not (
        args.expect_rounds and args.expect_archs and args.base and args.cand
    ):
        parser.error("coverage checks require both --expect-rounds and --expect-archs with A/B")
    if args.scoreboard:
        if args.run or args.base or args.cand or args.json_out:
            parser.error("--scoreboard accepts only an optional input file and --md-out")
        try:
            md = scoreboard(json.loads(args.scoreboard.read_text(encoding="utf-8")))
        except (ValueError, TypeError, KeyError, OSError) as exc:
            parser.error(str(exc))
        if args.md_out:
            args.md_out.parent.mkdir(parents=True, exist_ok=True)
            args.md_out.write_text(md, encoding="utf-8")
        print(md, end="")
        return 0

    suites = tuple(s.strip() for s in args.suites.split(",") if s.strip())
    for s in suites:
        if s not in PARSERS:
            raise SystemExit(f"Unknown suite: {s}")

    if args.base and args.cand:
        base_snap = load_snapshot(args.base, suites)
        cand_snap = load_snapshot(args.cand, suites)
        diff = compare_snapshots(base_snap, cand_snap, args.regress_threshold)
        if args.expect_rounds:
            for side, snap in (("base", base_snap), ("cand", cand_snap)):
                issues = check_coverage(snap, suites, args.expect_archs, args.expect_rounds)
                diff["missing"].extend(f"{side}/{issue}" for issue in issues)
        md = format_markdown_report(diff, args.base_label, args.cand_label)
        if diff["missing"] or not diff["suites"]:
            md = "**INCOMPLETE comparison** " + ", ".join(diff["missing"] or ["no common suites"]) + "\n\n" + md
        print(md, end="")
        if args.md_out:
            args.md_out.parent.mkdir(parents=True, exist_ok=True)
            args.md_out.write_text(md, encoding="utf-8")
        if args.json_out:
            args.json_out.parent.mkdir(parents=True, exist_ok=True)
            args.json_out.write_text(
                json.dumps({"base": base_snap, "cand": cand_snap, "diff": diff}, indent=2) + "\n",
                encoding="utf-8",
            )
        if diff["missing"] or not diff["suites"]:
            return 2
        if args.fail_on_regression and any(
            info["delta_pct"] <= -args.regress_threshold for info in diff["suites"].values()
        ):
            return 1
        return 0

    if args.run:
        snap = load_snapshot(args.run, suites)
        md = format_single_summary(snap)
        print(md, end="")
        if args.md_out:
            args.md_out.parent.mkdir(parents=True, exist_ok=True)
            args.md_out.write_text(md, encoding="utf-8")
        if args.json_out:
            args.json_out.parent.mkdir(parents=True, exist_ok=True)
            args.json_out.write_text(json.dumps(snap, indent=2) + "\n", encoding="utf-8")
        return 0

    parser.error("Provide either --run <paths...> or both --base <paths...> and --cand <paths...>")
    return 2


if __name__ == "__main__":
    sys.exit(main())
