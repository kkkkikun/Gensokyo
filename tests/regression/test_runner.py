"""Runner contract checks. These are harness tests, never kernel/LTP results."""

import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("regression", Path(__file__).resolve().parents[2] / "scripts/regression.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)

SUCCESS = {"returncode": 0, "timed_out": False}
BOOT = """========== START test_write ==========
Hello operating system contest.
========== END test_write ==========
Gensokyo: user elf: live processes after the run: 0
Gensokyo: user elf: unsupported syscalls count=0 first=0 last=0
Gensokyo: user elf: the program ended with Exited(0), free frames before=123 after=123
Gensokyo: user elf program result: Exited(0)
Gensokyo: boot ok (arch=riscv64)
Gensokyo: shutdown
"""


class VerdictTests(unittest.TestCase):
    def test_execve_uses_the_actual_auxiliary_program_end_marker(self):
        output = BOOT.replace("test_write", "test_execve").replace("END test_execve", "END main")
        self.assertEqual(runner.classify_boot(SUCCESS, output, "execve", "main"), (None, None))
        self.assertEqual(runner.classify_boot(SUCCESS, output, "execve")[0], "failed")

    def test_missing_audit_cannot_support_a_success_claim(self):
        self.assertEqual(runner.classify_boot(SUCCESS, BOOT.replace("unsupported syscalls count=0 first=0 last=0", ""), "write")[1], "missing_syscall_audit")
    def test_boot_success_only_allows_oracle_does_not_pass_test(self):
        self.assertEqual(runner.classify_boot(SUCCESS, BOOT, "write"), (None, None))

    def test_timeout_wins_even_with_earlier_success_text(self):
        self.assertEqual(runner.classify_boot(dict(SUCCESS, timed_out=True), BOOT, "write")[0], "timeout")

    def test_crash_wins_even_with_success_text(self):
        for text in (BOOT + "Gensokyo: PANIC: later failure", BOOT + "Gensokyo: TRAP fatal"):
            self.assertEqual(runner.classify_boot(SUCCESS, text, "write")[0], "crashed")
        self.assertEqual(runner.classify_boot(dict(SUCCESS, returncode=1), BOOT, "write")[0], "crashed")

    def test_duplicate_missing_and_reversed_markers(self):
        start = "========== START test_write =========="
        end = "========== END test_write =========="
        for text in (BOOT + start, BOOT.replace(end, ""), BOOT.replace(start, "TEMP").replace(end, start).replace("TEMP", end)):
            self.assertEqual(runner.classify_boot(SUCCESS, text, "write")[1], "missing_duplicate_or_reversed_markers")

    def test_no_success_for_missing_shutdown_or_leak(self):
        self.assertEqual(runner.classify_boot(SUCCESS, BOOT.replace("Gensokyo: shutdown", ""), "write")[0], "failed")
        for text in (BOOT.replace("after=123", "after=122"), BOOT.replace("free frames before=123 after=123", "")):
            self.assertEqual(runner.classify_boot(SUCCESS, text, "write")[1], "frame_accounting")

    def test_checker_must_be_nonempty_valid_matching_and_successful(self):
        def oracle(total, passed, name="test_write"):
            return "upstream checker result: " + json.dumps({"name": name, "all": total, "passed": passed})
        for text in ("", oracle(0, 0), oracle(2, 3), oracle(True, True), oracle(2, 2, "test_uname"), oracle(2, 2) + "\n" + oracle(2, 2)):
            self.assertEqual(runner.classify_checker(SUCCESS, text, "write")[0], "error")
        self.assertEqual(runner.classify_checker(SUCCESS, oracle(2, 1), "write")[0], "failed")
        self.assertEqual(runner.classify_checker(dict(SUCCESS, returncode=1), oracle(2, 2), "write")[0], "failed")
        self.assertEqual(runner.classify_checker(SUCCESS, oracle(2, 2), "write")[0], "passed")


class SelectionTests(unittest.TestCase):
    def setUp(self):
        self.manifest = json.loads((runner.ROOT / "tests/regression/basic.json").read_text())

    def test_manifest_contains_exactly_32_unique_cases(self):
        self.assertEqual(len(self.manifest["cases"]), 32)
        self.assertEqual(len(set(self.manifest["cases"])), 32)
        grouped = {name for names in self.manifest["groups"].values() for name in names}
        self.assertEqual(grouped, set(self.manifest["cases"]))

    def test_default_core_and_group_union(self):
        self.assertEqual(set(runner.select(self.manifest, [], [], None)), set(self.manifest["groups"]["core"]))
        self.assertEqual(set(runner.select(self.manifest, ["write"], ["memory"], None)), {"write", "brk", "mmap", "munmap"})

    def test_retry_selects_failures_and_unrun_but_not_passes(self):
        previous = {"phase": "finished", "cases": [{"name": name, "status": status} for name, status in (("write", "passed"), ("brk", "timeout"), ("uname", "not_run"))]}
        self.assertEqual(set(runner.select(self.manifest, [], [], previous)), {"brk", "uname"})
        self.assertEqual(runner.select(self.manifest, ["write", "brk"], [], previous), ["brk"])
        with self.assertRaises(ValueError):
            runner.select(self.manifest, [], [], dict(previous, phase="running"))
        with self.assertRaises(ValueError):
            runner.select(self.manifest, ["invented"], [], None)


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux process group contract")
class ProcessTests(unittest.TestCase):
    def test_timeout_kills_descendant_and_preserves_partial_log(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "timeout.log"
            code = "import subprocess,sys,time; p=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)']); print(p.pid,flush=True); time.sleep(60)"
            result = runner.command([sys.executable, "-c", code], log, 0.3)
            self.assertTrue(result["timed_out"])
            child = int(log.read_text().strip())
            stat = Path("/proc") / str(child) / "stat"
            self.assertTrue(not stat.exists() or stat.read_text().split()[2] == "Z")

    def test_nonzero_exit_and_log_cannot_be_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "error.log"
            result = runner.command([sys.executable, "-c", "print('failure'); raise SystemExit(7)"], log, 3)
            self.assertEqual(result["returncode"], 7)
            self.assertIn("failure", log.read_text())
            with self.assertRaises(FileExistsError):
                runner.command([sys.executable, "-c", "pass"], log, 3)


if __name__ == "__main__":
    unittest.main()
