"""Require complete, unambiguous group boundaries before judging a run."""
from pathlib import Path
import runpy
import unittest

extract = runpy.run_path(str(Path(__file__).resolve().parents[2] / "scripts/replay-judges.py"))["extract"]


class ReplayTests(unittest.TestCase):
    key = "lmbench-musl"
    start = f"#### OS COMP TEST GROUP START {key} ####"
    end = f"#### OS COMP TEST GROUP END {key} ####"

    def test_extract_only_group(self):
        data = "before" + self.start + "\noutput\n" + self.end + "after"
        self.assertEqual(extract(data, self.key), "\noutput\n")

    def test_reject_incomplete_repeated_or_reversed(self):
        for data in (self.start, self.end, self.end + self.start,
                     (self.start + self.end) * 2):
            with self.subTest(data=data), self.assertRaises(ValueError):
                extract(data, self.key)
