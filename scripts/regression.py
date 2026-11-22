#!/usr/bin/env python3
"""Focused basic regression on Linux/WSL, using the existing initrd adapter.

One batch builds one kernel, then boots a separate QEMU for every selected
program. This is a development adapter, not the contest disk entry or an LTP
runner. No artifact from a previous batch is silently reused. Full logs and
an atomic summary survive build errors, case failures and interruption.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
BAD = {"failed", "timeout", "crashed", "error", "not_run"}


def digest(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def tree_digest():
    """Hash build/runtime inputs, including untracked source and vendor files.

    Private config, outputs and test images are excluded. Test ELF/checker
    bytes are fingerprinted separately. This is a dirty source fingerprint,
    never a claim that HEAD contains the tested implementation.
    """
    paths = [ROOT / p for p in ("Cargo.toml", "Cargo.lock", "Makefile", "config/cargo.toml")]
    for directory in ("kernel", "scripts", "vendor", "tests/regression"):
        paths.extend(p for p in (ROOT / directory).rglob("*")
                     if p.is_file() and "__pycache__" not in p.parts
                     and p.suffix not in (".pyc", ".img"))
    h = hashlib.sha256()
    for path in sorted(paths):
        h.update(path.relative_to(ROOT).as_posix().encode() + b"\0")
        h.update(digest(path).encode() + b"\n")
    return h.hexdigest()


def stop_group(process):
    # A timed-out shell can have live QEMU descendants even after it exits.
    # Kill the whole dedicated process group, never another batch's QEMU.
    for sig, grace in ((signal.SIGTERM, 2), (signal.SIGKILL, 2)):
        try:
            os.killpg(process.pid, sig)
        except ProcessLookupError:
            break
        if sig == signal.SIGTERM:
            # Reap the leader, but allow the full grace period for descendants.
            until = time.monotonic() + grace
            while time.monotonic() < until:
                process.poll()
                try:
                    os.killpg(process.pid, 0)
                except ProcessLookupError:
                    break
                time.sleep(0.02)
    process.wait()


def command(argv, log, timeout, env=None):
    started = time.monotonic()
    record = {"argv": argv, "log": str(log), "timeout_seconds": timeout}
    with Path(log).open("xb") as output:
        try:
            process = subprocess.Popen(argv, cwd=ROOT, stdout=output,
                                       stderr=subprocess.STDOUT, env=env,
                                       start_new_session=True)
        except OSError as error:
            record.update(returncode=None, timed_out=False, error=str(error))
        else:
            try:
                record.update(returncode=process.wait(timeout=timeout), timed_out=False)
            except subprocess.TimeoutExpired:
                stop_group(process)
                record.update(returncode=process.returncode, timed_out=True)
            except BaseException:
                stop_group(process)
                raise
    record["elapsed_seconds"] = round(time.monotonic() - started, 3)
    return record


def classify_boot(run, text, name, end_name=None):
    """Require complete kernel and program evidence before calling the oracle."""
    if run.get("error"):
        return "error", "launch_error"
    if run["timed_out"]:
        return "timeout", "boot_timeout"
    if "Gensokyo: PANIC:" in text or "Gensokyo: TRAP " in text:
        return "crashed", "kernel_fault"
    if run["returncode"] != 0:
        return "crashed", "qemu_exit"
    start = "========== START test_%s ==========" % name
    end = "========== END %s ==========" % (end_name or "test_" + name)
    if text.count(start) != 1 or text.count(end) != 1 or text.find(start) >= text.find(end):
        return "failed", "missing_duplicate_or_reversed_markers"
    required = ["Gensokyo: user elf program result: Exited(0)",
                "Gensokyo: user elf: live processes after the run: 0",
                "Gensokyo: boot ok (arch=riscv64)", "Gensokyo: shutdown"]
    if any(token not in text for token in required):
        return "failed", "incomplete_kernel_evidence"
    frames = re.findall(r"free frames before=(\d+) after=(\d+)", text)
    if len(frames) != 1 or frames[0][0] != frames[0][1]:
        return "failed", "frame_accounting"
    if len(re.findall(r"unsupported syscalls count=(\d+) first=(\d+) last=(\d+)", text)) != 1:
        return "failed", "missing_syscall_audit"
    return None, None


def classify_checker(run, text, name):
    if run.get("error") or run.get("timed_out"):
        return "error", "checker_unavailable"
    prefix = "upstream checker result: "
    rows = [line[len(prefix):] for line in text.splitlines() if line.startswith(prefix)]
    try:
        if len(rows) != 1:
            raise ValueError("missing or duplicate checker result")
        result = json.loads(rows[0])
        if result["name"] != "test_" + name:
            raise ValueError("wrong checker")
        total, passed = result["all"], result["passed"]
        if type(total) is not int or type(passed) is not int or not 0 <= passed <= total or total == 0:
            raise ValueError("invalid checker counts")
    except (ValueError, KeyError, TypeError):
        return "error", "invalid_checker_result"
    if run["returncode"] == 0 and passed == total:
        return "passed", "upstream_checker_accepted"
    return "failed", "upstream_checker_rejected"


def select(manifest, cases, groups, previous):
    known = manifest["cases"]
    requested = set(cases)
    for group in groups:
        if group == "all":
            requested.update(known)
            continue
        if group not in manifest["groups"]:
            raise ValueError("unknown group: " + group)
        requested.update(manifest["groups"][group])
    if previous is not None:
        if previous.get("phase") not in ("finished", "build_failed", "interrupted", "error"):
            raise ValueError("retry input must be a terminal batch, not a live summary")
        retry = {row["name"] for row in previous["cases"] if row["status"] in BAD}
        requested = requested & retry if cases or groups else retry
    elif not cases and not groups:
        requested.update(manifest["groups"]["core"])
    if requested - set(known):
        raise ValueError("unknown case(s): " + ", ".join(sorted(requested - set(known))))
    return [name for name in known if name in requested]


def save(summary, directory):
    temporary = directory / "summary.json.tmp"
    temporary.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
    temporary.replace(directory / "summary.json")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", nargs="*")
    parser.add_argument("--group", action="append", default=[])
    parser.add_argument("--failed-from", type=Path)
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--print-timeouts", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--timeout", type=float, default=30)
    parser.add_argument("--build-timeout", type=float, default=300)
    args = parser.parse_args()
    if not 0 < args.timeout <= 600 or not 0 < args.build_timeout <= 1800:
        parser.error("timeout must be in (0,600], build timeout in (0,1800]")
    manifest_path = ROOT / "tests/regression/basic.json"
    manifest = json.loads(manifest_path.read_text())
    previous = None
    try:
        if args.failed_from:
            previous = json.loads(args.failed_from.read_text())
            if (previous["schema"], previous["suite"], previous["arch"], previous["adapter"]) != (1, "basic", "riscv64", "initrd"):
                raise ValueError("retry input must be a basic/riscv64/initrd summary")
        names = select(manifest, args.cases, args.group, previous)
    except (ValueError, KeyError, TypeError) as error:
        parser.error(str(error))
    if args.list:
        print(" ".join(names))
        return 0
    if args.print_timeouts:
        print(float(args.timeout), float(args.build_timeout))
        return 0
    if not names:
        parser.error("selection is empty; no tests were run")
    if os.name != "posix":
        parser.error("execute inside Linux/WSL or the fixed contest container")
    directory = ROOT / "logs/regression" / (time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + "-" + uuid.uuid4().hex[:8])
    directory.mkdir(parents=True, exist_ok=False)
    summary = {"schema": 1, "suite": "basic", "arch": "riscv64", "adapter": "initrd",
               "manifest_sha256": digest(manifest_path), "source_ref": manifest["source_ref"],
               "source_fingerprint": tree_digest(), "phase": "building", "builds": [],
               "retry_from": str(args.failed_from.resolve()) if args.failed_from else None,
               "cases": [{"name": name, "status": "not_run", "reason": "pending"} for name in names]}
    save(summary, directory)
    print("Results:", directory, flush=True)
    try:
        for label, argv in (
            ("programs", ["bash", "scripts/official-basic.sh", *names]),
            ("kernel", ["bash", "scripts/build.sh", "riscv64", "release", "user-elf"]),
        ):
            env = dict(os.environ, VARIANTS="adapted")
            record = command(argv, directory / (label + "-build.log"), args.build_timeout, env)
            summary["builds"].append(record)
            if record.get("error") or record["timed_out"] or record["returncode"] != 0:
                summary["phase"] = "build_failed"
                for row in summary["cases"]:
                    row["reason"] = label + "_build_failed"
                return 1
        kernel = ROOT / "kernel-rv"
        summary["kernel_sha256"] = digest(kernel)
        checker_dir = ROOT / "tests-artifacts/official-basic/basic/user/src/oscomp"
        summary["checker_sha256"] = {p.name: digest(p) for p in sorted(checker_dir.glob("*.py"))}
        for row in summary["cases"]:
            row["elf_sha256"] = digest(ROOT / ("tests-artifacts/official-basic/out/" + row["name"] + "-adapted.elf"))
        if tree_digest() != summary["source_fingerprint"]:
            raise RuntimeError("source changed during build; discard this batch")
        summary["phase"] = "running"
        save(summary, directory)
        for row in summary["cases"]:
            name = row["name"]
            elf = ROOT / ("tests-artifacts/official-basic/out/" + name + "-adapted.elf")
            if tree_digest() != summary["source_fingerprint"] or digest(kernel) != summary["kernel_sha256"] or digest(elf) != row["elf_sha256"]:
                raise RuntimeError("kernel/test artifact changed during batch")
            log = directory / (name + ".serial.log")
            row.update(status="running", reason="boot_in_progress")
            save(summary, directory)
            env = dict(os.environ, INITRD=str(elf), MEMORY="1G")
            env.pop("DISK", None)
            env.pop("QEMU_TRACE", None)
            run = command(["bash", "scripts/run.sh", "riscv64"], log, args.timeout,
                          env)
            row["run"] = run
            identity = manifest.get("aliases", {}).get(name, name)
            serial = log.read_text(errors="replace")
            audit = re.findall(r"unsupported syscalls count=(\d+) first=(\d+) last=(\d+)", serial)
            row["unsupported_calls"] = dict(zip(("count", "first", "last"), map(int, audit[0]))) if len(audit) == 1 else None
            status, reason = classify_boot(run, serial, identity, manifest.get("end_markers", {}).get(name))
            if status is None:
                check_log = directory / (name + ".checker.log")
                checker = command([sys.executable, "scripts/official-check.py", str(log), str(checker_dir), name], check_log, 15)
                row["checker"] = checker
                status, reason = classify_checker(checker, check_log.read_text(errors="replace"), identity)
                row["upstream_passed"] = status == "passed"
                if status == "passed" and row["unsupported_calls"]["count"]:
                    status, reason = "failed", "unsupported_syscalls"
            row.update(status=status, reason=reason)
            save(summary, directory)
            print(name + ": " + status + " (" + reason + ")", flush=True)
        if tree_digest() != summary["source_fingerprint"] or digest(kernel) != summary["kernel_sha256"]:
            raise RuntimeError("source/kernel changed during execution; results are invalid")
        if summary["checker_sha256"] != {p.name: digest(p) for p in sorted(checker_dir.glob("*.py"))}:
            raise RuntimeError("checker source changed during execution; results are invalid")
        summary["phase"] = "finished"
        return int(any(row["status"] != "passed" for row in summary["cases"]))
    except KeyboardInterrupt:
        summary["phase"] = "interrupted"
        for row in summary["cases"]:
            if row["status"] == "running":
                row.update(status="error", reason="interrupted_during_case")
        return 130
    except (OSError, RuntimeError) as error:
        summary.update(phase="error", error=str(error))
        for row in summary["cases"]:
            if row["status"] != "not_run":
                row.update(observed_status=row["status"], status="error", reason="batch_invalidated")
            else:
                row["reason"] = "batch_error_before_execution"
        return 2
    finally:
        summary["counts"] = {status: sum(row["status"] == status for row in summary["cases"])
                             for status in ("passed", "failed", "timeout", "crashed", "error", "not_run", "skipped")}
        summary["finished_utc"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        save(summary, directory)


if __name__ == "__main__":
    sys.exit(main())
