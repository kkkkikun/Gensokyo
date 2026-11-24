"""Early observations cannot silently turn exits/messages into LTP passes."""
from pathlib import Path
import json
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).parents[2] / "scripts/report-ltp-probe.py"
ACTIVE = "Gensokyo: root namespace active: additive RAM, lower files readonly\n"
CASE = ("Gensokyo: disk suite begin: /musl/ltp/testcases/bin/exit01\n"
        "exit01 1 TPASS: sample message\n"
        "Gensokyo: disk suite result: /musl/ltp/testcases/bin/exit01: exited=0\n"
        "Gensokyo: disk suite accounting: frames=8->8 live=0 heap=x->y\n")
AUDIT = "Gensokyo: root namespace released: heap=base->base balanced=true\n"
END = "Gensokyo: boot ok\nGensokyo: shutdown\n"


class LtpObservationTests(unittest.TestCase):
    def run_report(self, text):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "serial.log").write_text(text, encoding="utf-8")
            result = subprocess.run([sys.executable, str(SCRIPT), directory, "0", "same", "same"], capture_output=True, text=True)
            return result.returncode, json.loads((root / "summary.json").read_text(encoding="utf-8")), (root / "case-00.serial.log").read_text(encoding="utf-8")

    def test_exit_and_pass_message_are_observations_not_adjudication(self):
        status, summary, raw = self.run_report(ACTIVE + CASE + AUDIT + END)
        self.assertEqual(status, 0)
        self.assertIsNone(summary["ltp_pass_count"])
        self.assertEqual(summary["cases"][0]["ltp_verdict"], "not_adjudicated")
        self.assertEqual(sum(row["observation"] == "not_run" for row in summary["cases"]), 5)
        self.assertIn("TPASS", raw)

    def test_truncated_namespace_keeps_failure_summary_and_raw_messages(self):
        status, summary, raw = self.run_report(ACTIVE + CASE + END)
        self.assertEqual(status, 1)
        self.assertTrue(summary["integrity_problems"])
        self.assertFalse(summary["cases"][0]["balanced_resources"])
        self.assertIn("TPASS", raw)
