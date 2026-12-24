"""Regression tests for scripts/perf-score.py."""

import importlib.util
import json
from pathlib import Path
import unittest


def _load_perf_score():
    root = Path(__file__).resolve().parents[2]
    spec = importlib.util.spec_from_file_location("perf_score", root / "scripts" / "perf-score.py")
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod


PERF = _load_perf_score()


class PerfScoreTest(unittest.TestCase):
    def test_lmbench_parser(self):
        sample = """
#### OS COMP TEST GROUP START lmbench-glibc ####
Simple syscall: 1.8500 microseconds
File /var/tmp/XXX write bandwidth:200000 KB/sec
Pagefaults on /var/tmp/XXX: 0.0500 microseconds
0.524288 120.5
file system latency
0k 100 50000 75000
1k 100 40000 70000
4k 100 30000 65000
10k 100 20000 60000
Bandwidth measurements
Pipe bandwidth: 450.00 MB/sec
0.524288 2400.00
0.524288 2100.00
0.524288 14000.00
0.524288 1200.00
context switch overhead
"size=32k ovr=8.68
2 33.63
96 391.97
#### OS COMP TEST GROUP END lmbench-glibc ####
"""
        m = PERF.parse_lmbench(sample, "glibc")
        self.assertAlmostEqual(m["simple_syscall"][0], 1.85)
        self.assertFalse(m["simple_syscall"][1])
        self.assertAlmostEqual(m["pipe_bw"][0], 450.0)
        self.assertTrue(m["pipe_bw"][1])
        self.assertAlmostEqual(m["file_write_bw"][0], 200000.0)
        self.assertAlmostEqual(m["lat_mmap_512k"][0], 120.5)
        self.assertFalse(m["lat_mmap_512k"][1])
        self.assertAlmostEqual(m["lat_fs_0k_create"][0], 50000.0)
        self.assertAlmostEqual(m["lat_fs_10k_delete"][0], 60000.0)
        self.assertTrue(m["lat_fs_0k_create"][1])
        self.assertAlmostEqual(m["bw_file_rd_io_only"][0], 2400.0)
        self.assertAlmostEqual(m["bw_file_rd_open2close"][0], 2100.0)
        self.assertAlmostEqual(m["bw_mmap_rd_mmap_only"][0], 14000.0)
        self.assertAlmostEqual(m["bw_mmap_rd_open2close"][0], 1200.0)
        self.assertAlmostEqual(m["lat_ctx_32k_2p"][0], 33.63)
        self.assertAlmostEqual(m["lat_ctx_32k_96p"][0], 391.97)

    def test_iperf_and_netperf_parsers(self):
        sample = """
#### OS COMP TEST GROUP START netperf-musl ####
====== netperf UDP_STREAM begin ======
 32000    1000   1.00        71106      0     566.88
 32000           1.00        71106            560.12
====== netperf UDP_STREAM end: success ======
====== netperf TCP_RR begin ======
32000  32000  64       64      1.00     6955.59
====== netperf TCP_RR end: success ======
#### OS COMP TEST GROUP END netperf-musl ####
#### OS COMP TEST GROUP START iperf-musl ####
====== iperf BASIC_TCP begin ======
[  5]   0.00-2.00   sec  1.22 GBytes  5.22 Gbits/sec    0             sender
[  5]   0.00-2.00   sec  1.22 GBytes  5.21 Gbits/sec                  receiver
====== iperf BASIC_TCP end: success ======
====== iperf PARALLEL_UDP begin ======
[  5]   0.00-2.00   sec   35 MBytes   150 Mbits/sec  0.1 ms  0/10 (0%)  receiver
[SUM]   0.00-2.00   sec  180 MBytes   752 Mbits/sec  0.1 ms  0/50 (0%)  receiver
====== iperf PARALLEL_UDP end: success ======
#### OS COMP TEST GROUP END iperf-musl ####
"""
        np_m = PERF.parse_netperf(sample, "musl")
        self.assertAlmostEqual(np_m["udp_stream"][0], 560.12)
        self.assertAlmostEqual(np_m["tcp_rr"][0], 6955.59)
        ip_m = PERF.parse_iperf(sample, "musl")
        self.assertAlmostEqual(ip_m["basic_tcp"][0], 5210.0)
        self.assertAlmostEqual(ip_m["parallel_udp"][0], 752.0)

    def test_compare_detects_regression_and_improvement(self):
        base = {
            "lmbench": {
                "glibc-la": {
                    "file_write_bw": {"value": 300000.0, "higher_better": True, "unit": "KB/s"},
                    "fork_exit": {"value": 5000.0, "higher_better": False, "unit": "us"},
                }
            }
        }
        cand = {
            "lmbench": {
                "glibc-la": {
                    "file_write_bw": {"value": 150000.0, "higher_better": True, "unit": "KB/s"},
                    "fork_exit": {"value": 4000.0, "higher_better": False, "unit": "us"},
                }
            }
        }
        diff = PERF.compare_snapshots(base, cand, regress_threshold_pct=5.0)
        self.assertEqual(len(diff["regressions"]), 1)
        self.assertEqual(diff["regressions"][0]["metric"], "file_write_bw")
        self.assertAlmostEqual(diff["regressions"][0]["delta_pct"], -50.0, places=1)
        self.assertEqual(len(diff["improvements"]), 1)
        self.assertEqual(diff["improvements"][0]["metric"], "fork_exit")
        self.assertAlmostEqual(diff["improvements"][0]["delta_pct"], 25.0, places=1)
        self.assertLess(diff["weighted_perf_index"], 100.0)


    def test_distinguish_libc_arguments_and_nested_regex(self):
        text = """#### OS COMP TEST GROUP START libcbench-musl ####
b_regex_search ("(a|b|c)*d*b")
  time: 0.3, virt: 100
b_regex_search ("a{25}b")
  time: 0.4, virt: 100
#### OS COMP TEST GROUP END libcbench-musl ####"""
        rows = PERF.parse_libcbench(text, "musl")
        self.assertEqual(len(rows), 3)
        self.assertEqual(PERF.markdown_metric("a|b"), r"a\|b")
        self.assertAlmostEqual(rows["total_time"][0], 0.7)
        self.assertFalse(PERF.parse_libcbench(text, "glibc"))
        self.assertFalse(PERF.parse_libcbench(text.partition("#### OS COMP TEST GROUP END")[0], "musl"))

    def test_missing_column_and_short_round(self):
        metric = {"value": 1, "samples": [1], "higher_better": False}
        base = {"lmbench": {"musl-rv": {"fork_exit": metric}}}
        self.assertEqual(PERF.compare_snapshots(base, {})["missing"], ["lmbench/musl-rv/fork_exit"])
        issues = PERF.check_coverage(base, ("lmbench",), ["riscv64"], 2)
        self.assertTrue(any("glibc-rv" in i for i in issues))
        self.assertTrue(any("fork_exit" in i for i in issues))

    def test_cyclic_inactive_thread_is_visible(self):
        text = """====== cyclictest STRESS_P8 begin ======
T: 0 (10) P:99 I:1000 C: 1000 Min: 9 Act: 16 Avg: 31 Max: 110
T: 1 (11) P:99 I:1500 C: 0 Min:1000000 Act: 0 Avg: 0 Max: 0
====== cyclictest STRESS_P8 end: success ======"""
        rows = PERF.parse_cyclictest(text, "glibc")
        self.assertEqual(rows["stress_p8_avg"][0], 31)
        self.assertEqual(rows["stress_p8_active_threads"][0], 1)
        snap = PERF.aggregate_median({"cyclictest": {"glibc-la": {k: [v] for k, v in rows.items()}}})
        issues = PERF.check_coverage(snap, ("cyclictest",), ["loongarch64"], 1)
        self.assertTrue(any("inactive threads" in i for i in issues))

    def test_official_report_does_not_mix_runs(self):
        data = json.loads((Path(__file__).resolve().parents[2] / "docs/performance-scores.json").read_text())
        data["runs"] = [
            {"version": "a", "total": 2658.44, "functional": 2094, "scores": {"iozone": [37.4, 35.51, 36.78, 36.26]}},
            {"version": "b", "total": None, "functional": None, "scores": {"netperf": [0, 0, 0, 0]}},
        ]
        data["tenth"] = 2701
        report = PERF.scoreboard(data)
        expected_ref = f"{sum(sum(v) for v in data['reference'].values()):.2f}"
        expected_iozone_gap = f"{sum(data['reference']['iozone']) - 145.95:.2f}"
        self.assertIn(expected_ref, report)
        self.assertIn("2711.00", report)
        self.assertIn("91.56", report)
        self.assertIn(f"| iozone | 145.95 | {expected_iozone_gap} |", report)
        self.assertIn("| iozone | — |", report.split("## b")[1])
        self.assertIn("| netperf | 0.00 |", report)
        for bad in ([1, 2], [0, 0, 0, -1], [0, 0, 0, float("nan")], 600):
            data["runs"][0]["scores"]["iozone"] = bad
            with self.assertRaises(ValueError):
                PERF.scoreboard(data)


if __name__ == "__main__":
    unittest.main()
