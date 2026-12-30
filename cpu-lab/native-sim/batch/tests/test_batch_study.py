"""Acceptance tests for the integrated release T11 executable."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class BatchStudyTest(unittest.TestCase):
    def setUp(self):
        self.binary = Path(os.environ["SYL_BATCH_STUDY"]).resolve(strict=True)

    def run_study(self, mode):
        with tempfile.TemporaryDirectory(prefix="syl-t11-test-") as root:
            out = Path(root) / "run"
            env = os.environ.copy()
            env["SYL_CUDA_CACHE_DIR"] = str(Path(root) / "probe-cache")
            run = subprocess.run(
                [self.binary, out, mode, "8", "20261231", "257"],
                capture_output=True, text=True, env=env, timeout=240,
            )
            rows = [json.loads(line) for line in (out / "report.ndjson").read_text().splitlines()]
            return run, rows

    def assert_detail(self, rows, engines):
        batches = [1, 16, 256, 257]
        expected_edges = {0: 2, 15: 4, 255: 6, 256: 8}
        self.assertEqual(rows[0]["batches"], batches)
        self.assertEqual(rows[0]["seed"], 20261231)
        self.assertEqual(
            {probe["lane"]: probe["edge"] for probe in rows[0]["probes"]}, expected_edges
        )
        for engine in engines:
            for batch in batches:
                for mutated in (False, True):
                    with self.subTest(engine=engine, batch=batch, mutated=mutated):
                        lanes = [
                            row for row in rows
                            if row["kind"] == "trace_lane" and row["engine"] == engine
                            and row["batch"] == batch and row["mutated"] == mutated
                        ]
                        summary = [
                            row for row in rows
                            if row["kind"] == "trace_summary" and row["engine"] == engine
                            and row["batch"] == batch and row["mutated"] == mutated
                        ]
                        self.assertEqual([row["lane"] for row in lanes], list(range(batch)))
                        self.assertEqual(len(summary), 1)
                        self.assertEqual(summary[0]["status"], "pass")
                        detections = []
                        expected_seen = []
                        for lane in lanes:
                            self.assertEqual(lane["status"], "pass")
                            self.assertIsNone(lane["conformance_first_diff"])
                            self.assertIsNone(lane["mutation_schedule_first_diff"])
                            edge = expected_edges.get(lane["lane"]) if mutated else None
                            self.assertEqual(lane["expected_mutation_edge"], edge)
                            diff = lane["mutation_first_diff"]
                            if edge is None:
                                self.assertIsNone(diff)
                            else:
                                expected_seen.append(edge)
                                detections.append(diff["detected_ns"])
                                self.assertEqual((diff["lane"], diff["edge"], diff["port"]),
                                                 (lane["lane"], edge, "marker"))
                                self.assertEqual((diff["expected"][1], diff["actual"][1]), (0, 1))
                                self.assertGreaterEqual(diff["detected_ns"], diff["sample_available_ns"])
                        self.assertEqual(summary[0]["latest_first_failure_edge"],
                                         max(expected_seen, default=None))
                        self.assertEqual(summary[0]["slowest_first_failure_detected_ns"],
                                         max(detections, default=None))

    def test_cpu_boundary_and_mutation(self):
        run, rows = self.run_study("cpu")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(rows[-1]["status"], "pass")
        engines = ["scalar", "batch_cpu", "fast_batch_cpu"]
        self.assert_detail(rows, engines)
        hot = [row for row in rows if row["kind"] == "throughput"]
        self.assertEqual(len(hot), 24)
        for row in hot:
            self.assertEqual(row["comparison_scope"], "host_cpu")
            self.assertEqual(row["stimulus_location"], "precomputed_host_values")
            self.assertEqual(row["output_observation"], "final_host_words")
            self.assertGreater(row["hot"]["wall_ns"], 0)
            self.assertGreater(row["trajectories_per_second"], 0)

    @unittest.skipUnless(os.environ.get("SYL_BATCH_TEST_CUDA"), "enable a CUDA availability test explicitly")
    def test_cuda_verifies_or_reports_missing(self):
        run, rows = self.run_study("cuda")
        if run.returncode == 77:
            self.assertEqual(rows[-1]["status"], "cuda_unavailable")
            probe = next(row for row in rows if row["kind"] == "cuda_probe")
            self.assertEqual(probe["status"], "unavailable")
            self.assertTrue(probe["reason"])
            self.assertFalse(any(row["kind"] == "throughput" for row in rows))
            if os.environ["SYL_BATCH_TEST_CUDA"] == "required":
                self.fail(probe["reason"])
            return
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(rows[-1]["status"], "pass")
        self.assert_detail(rows, ["scalar", "cuda"])
        hot = [row for row in rows if row["kind"] == "throughput"]
        self.assertEqual(len(hot), 8)
        for row in hot:
            self.assertEqual(row["comparison_scope"], "device_cuda")
            self.assertEqual(row["stimulus_location"], "generated_per_edge_on_device")
            self.assertEqual(row["output_observation"], "bulk_final_device_digest")
        cache = [row for row in rows if row["kind"] == "cuda_cache"]
        self.assertEqual(len(cache), 8)
        for row in cache:
            self.assertEqual([entry["cache_hit"] for entry in row["pair"]], [False, True])
            self.assertEqual([entry["status"] for entry in row["pair"]], ["pass", "pass"])


if __name__ == "__main__":
    unittest.main()
