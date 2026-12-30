from argparse import Namespace
from pathlib import Path
import json
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
from dx import ATTESTATIONS, close
from pairs import summarize


class EvidenceTest(unittest.TestCase):
    def test_repair_requires_fault_and_scheduler_reads_block_attestation(self):
        events = [
            {"kind": "stage", "stage": stage, "monotonic_ns": index * 10}
            for index, stage in enumerate(("install", "learn", "implement", "repair"))
        ]
        events += [
            {"kind": "feedback", "role": "oracle", "stage": stage,
             "ok": True, "monotonic_ns": timestamp}
            for stage, timestamp in (("implement", 25), ("repair", 81))
        ]
        events.extend([{"kind": "feedback", "role": "warm", "stage": "repair", "ok": True, "elapsed_ns": 1}] * 21)
        with tempfile.TemporaryDirectory() as directory, patch("dx.save_diff", return_value=[]):
            folder = Path(directory)
            args = Namespace(
                folder=folder, status="pass", anomaly="", duplicate_facts=0, attest=ATTESTATIONS,
            )
            self.assertEqual(close(args, folder, events, "repair"), 1)
            outcome = json.loads((folder / "result.json").read_bytes())
            self.assertNotIn("repair", outcome["stage_seconds"])
            events.append({
                "kind": "feedback", "role": "fault", "stage": "repair",
                "ok": False, "returncode": 1, "monotonic_ns": 80,
            })
            self.assertEqual(close(args, folder, events, "repair"), 0)
            events.append({"kind": "internal-read", "scheduler": True, "path": "scheduler.syl"})
            self.assertEqual(close(args, folder, events, "repair"), 1)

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
