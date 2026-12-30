import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
from meter import digest, materialize, measure, run_case


class MeterTest(unittest.TestCase):
    def test_process_result_rss_and_timeout(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            run = measure(
                [sys.executable, "-c", "print('actual')"], path, path / "result", 10,
            )
            self.assertTrue(run["ok"])
            self.assertGreater(run["peak_rss_kib"], 0)
            self.assertEqual((path / "result/stdout").read_text(), "actual\n")
            stopped = measure(
                [sys.executable, "-c", "import time; time.sleep(60)"],
                path, path / "timeout", 0.05,
            )
            self.assertFalse(stopped["ok"])
            self.assertTrue(stopped["timed_out"])

    def test_failed_and_different_results_block_comparison(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            (path / "stimulus").write_text("workload")
            workload = {
                "kind": "heavy",
                "timeout_s": 10,
                "inputs": ["stimulus"],
                "equal_outputs": ["trace"],
                "variants": {
                    name: {"argv": [sys.executable, "-c", script]}
                    for name, script in {
                        "a": "from pathlib import Path; Path('trace').write_bytes(Path('stimulus').read_bytes())",
                        "b": "from pathlib import Path; Path('trace').write_text('different')",
                        "c": "raise SystemExit(3)",
                    }.items()
                },
            }
            row = run_case(path, path / "results", workload, workload["variants"])
            self.assertFalse(row["ok"])
            self.assertFalse(row["equal_outputs"])
            self.assertEqual(row["statistics"]["c"], {"successful": 0, "failed": 7})
            failure = (path / "results/007-c/trial.json").read_text()
            self.assertEqual(json.loads(failure)["returncode"], 3)
            self.assertEqual((path / "stimulus").read_text(), "workload")

    def test_resume_preserves_completed_and_interrupted_trials(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            (path / "stimulus").write_text("workload")
            output = path / "results"
            interrupted = output / "001-a"
            interrupted.mkdir(parents=True)
            (interrupted / "partial-log").write_text("preserve me")
            workload = {
                "kind": "heavy",
                "timeout_s": 10,
                "inputs": ["stimulus"],
                "variants": {"a": {"argv": [sys.executable, "-c", "print('trial')"]}},
            }
            row = run_case(path, output, workload, workload["variants"], resume=True)
            self.assertFalse(row["ok"])
            self.assertEqual(row["statistics"]["a"]["failed"], 1)
            self.assertEqual(row["statistics"]["a"]["successful"], 6)
            completed = digest(output / "002-a/trial.json")
            self.assertEqual(row, run_case(path, output, workload, workload["variants"], resume=True))
            self.assertEqual(completed, digest(output / "002-a/trial.json"))
            self.assertEqual((interrupted / "partial-log").read_text(), "preserve me")
            (path / "stimulus").write_text("another workload")
            with self.assertRaisesRegex(ValueError, "inventory changed"):
                run_case(path, output, workload, workload["variants"], resume=True)

    def test_input_snapshot_detects_mutation(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            source = path / "input.syl"
            source.write_text("initial")
            original = digest(source)
            source.write_text("changed")
            with self.assertRaisesRegex(ValueError, "input changed"):
                materialize(path, path / "tmp", {"input.syl": original})


if __name__ == "__main__":
    unittest.main()
