"""Test coordinator controls without accessing question material or author trees."""
import copy
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "bench/dx"))
from audit import roster
from freeze import TASKS, REGISTERED, digest, tree_digest


class CoordinatorTests(unittest.TestCase):
    def setUp(self):
        schedule = []
        for task in TASKS:
            order = ["Syl", "limi" if task == "P2" else "VexiiRiscv"]
            for author in ("first", "second"):
                schedule.append({"author": author, "task": task, "order": order[:]})
                order.reverse()
        self.lock = {"analyst": "observer", "schedule": schedule}

    def test_registration(self):
        self.assertEqual(digest(ROOT / "bench/registration.md"), REGISTERED)

    def test_separate_privileged_pair(self):
        trials = roster(self.lock)
        self.assertEqual(len(trials), 16)
        self.assertIn(("PRIV", "second", "VexiiRiscv"), trials)
        self.lock["schedule"] = [row for row in self.lock["schedule"] if row["task"] != "PRIV"]
        with self.assertRaises(ValueError):
            roster(self.lock)

    def test_order_family_and_participant_drift(self):
        for key, val in [("order", ["Syl", "VexiiRiscv"]), ("order", ["Syl", "limi"]),
                         ("author", "observer"), ("author", "first")]:
            changed = copy.deepcopy(self.lock)
            changed["schedule"][1][key] = val
            with self.assertRaises(ValueError):
                roster(changed)

    def test_bundle_hash(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            first = root / "alpha"
            first.write_bytes(b"a")
            before = tree_digest(root)
            first.write_bytes(b"b")
            self.assertNotEqual(tree_digest(root), before)
            first.write_bytes(b"a")
            first.rename(root / "beta")
            self.assertNotEqual(tree_digest(root), before)
            first.symlink_to(root / "beta")
            with self.assertRaises(ValueError):
                tree_digest(root)


if __name__ == "__main__":
    unittest.main()
