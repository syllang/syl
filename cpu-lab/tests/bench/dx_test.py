from argparse import Namespace
from pathlib import Path
import json
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
from dx import ATTESTATIONS, close
from meter import digest
from pairs import review_trial, summarize


class EvidenceTest(unittest.TestCase):
    def test_close_binds_current_diff_and_keeps_failed_feedback(self):
        with tempfile.TemporaryDirectory() as directory, patch("dx.save_diff", return_value=[]):
            folder = Path(directory)
            (folder / "implementation.diff").write_text("write measured implementation")
            final = folder / "final.diff"
            final.write_text("write measured repair")
            (folder / "trial.json").write_text('{"upstream":false}')
            hashes = (digest(folder / "implementation.diff"), digest(final))
            args = Namespace(
                folder=folder, status="pass", anomaly="", duplicate_facts=0, attest=ATTESTATIONS,
            )
            events = [
                {"kind": "stage", "stage": stage, "monotonic_ns": index * 10}
                for index, stage in enumerate(("install", "learn", "implement", "repair"))
            ]
            events += [
                {"kind": "feedback", "role": "oracle", "stage": stage, "diff_sha256": measured,
                 "ok": True, "monotonic_ns": timestamp}
                for stage, timestamp, measured in zip(("implement", "repair"), (25, 81), hashes)
            ]
            warm = {"kind": "feedback", "role": "warm", "stage": "repair", "ok": True, "elapsed_ns": 1}
            events.extend([warm] * 21)
            self.assertEqual(close(args, folder, events, "repair"), 1)
            outcome = json.loads((folder / "result.json").read_bytes())
            self.assertNotIn("repair", outcome["stage_seconds"])
            events.append({
                "kind": "feedback", "role": "fault", "stage": "repair",
                "ok": False, "returncode": 1, "monotonic_ns": 80, "diff_sha256": "broken",
            })
            self.assertEqual(close(args, folder, events, "repair"), 0)
            final.write_text("unverified changes after the oracle")
            self.assertEqual(close(args, folder, events, "repair"), 1)
            final.write_text("write measured repair")
            self.assertEqual(close(args, folder, events + [{**warm, "ok": False}], "repair"), 1)
            self.assertEqual(close(args, folder, events + [{
                "kind": "feedback", "role": "oracle", "stage": "repair", "ok": False,
            }], "repair"), 1)
            events.append({"kind": "internal-read", "scheduler": True, "path": "scheduler.syl"})
            self.assertEqual(close(args, folder, events, "repair"), 1)

    def test_pair_rejects_missing_raw_diff_even_if_complete_claimed(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            (folder / "trial.json").write_text("{}")
            (folder / "events.jsonl").write_text("")
            self.assertFalse(review_trial(folder, {}, {"complete": True, "status": "pass"}))

    def test_two_authors_counterbalanced_and_both_durations_required(self):
        tasks = {"P2", "V1", "V2"}
        references = {"P2": "limi"}
        pairs = {}
        for task in tasks:
            reference = references.get(task, "vexii")
            pairs[task] = [
                {
                    "author": f"author-{order}", "problems": [],
                    "platforms": {
                        "syl": {"sequence": order, "metrics": {"implement": 25, "repair": 5}},
                        reference: {"sequence": 3 - order, "metrics": {"implement": 20, "repair": 4}},
                    },
                }
                for order in (1, 2)
            ]
        result = summarize(pairs, "syl", references, "vexii", tasks, 1.25)
        self.assertTrue(result["complete"])
        pairs["P2"][0]["platforms"]["syl"]["metrics"]["repair"] = 6
        self.assertFalse(summarize(pairs, "syl", references, "vexii", tasks, 1.25)["complete"])
        self.assertTrue(summarize(pairs, "syl", references, "vexii", tasks, None)["complete"])
        pairs["V2"][1]["platforms"]["syl"]["sequence"] = 1
        self.assertFalse(summarize(pairs, "syl", references, "vexii", tasks, None)["complete"])


if __name__ == "__main__":
    unittest.main()
