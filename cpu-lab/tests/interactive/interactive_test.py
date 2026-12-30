"""Probe data integrity without requesting a measurement window."""

from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
import mvp


class TrialTests(unittest.TestCase):
    def test_mvp_budget_inclusive_and_measured_to_nanoseconds(self):
        times = [31_000_000] * 6 + [42_000_000]
        data = {"SESSION": {"four_snapshot_rss_kb": 40_000, "four_snapshot_hwm_kb": 40_000,
                            "cold_mvp_hwir_us": {"samples_ns": times.copy()}},
                "EMIT": {"cold_mvp_emit_us": {"samples_ns": times}}}
        self.assertFalse(mvp.assess(data)["misses"])
        times[-1] += 1
        data["SESSION"]["four_snapshot_hwm_kb"] += 1
        self.assertEqual(mvp.assess(data)["misses"], ["hwm_kib", "emit_p95_ns"])

    def test_mvp_hwir_gates_independent_of_emit_and_memory(self):
        times = [42_000_000, 1, 31_000_000, 2, 32_000_000, 3, 33_000_000]
        data = {"SESSION": {"four_snapshot_rss_kb": 12, "four_snapshot_hwm_kb": 14,
                            "cold_mvp_hwir_us": {"samples_ns": times}},
                "EMIT": {"cold_mvp_emit_us": {"samples_ns": [25_000_000] * 7}}}
        self.assertFalse(mvp.assess(data)["misses"])
        times[2] += 1
        self.assertEqual(mvp.assess(data)["misses"], ["hwir_p50_ns"])
        times[2] -= 1
        times[0] += 1
        self.assertEqual(mvp.assess(data)["misses"], ["hwir_p95_ns"])
        times.pop()
        with self.assertRaisesRegex(ValueError, "hwir"):
            mvp.assess(data)


if __name__ == "__main__":
    unittest.main()
