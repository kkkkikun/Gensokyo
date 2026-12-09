"""Regression tests for scripts/perf-score.py."""

import importlib.util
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
Pipe bandwidth: 450.00 MB/sec
File /var/tmp/XXX write bandwidth:200000 KB/sec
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


if __name__ == "__main__":
    unittest.main()
