"""Test coordinator controls without accessing question material or author trees."""
import copy
import json
import subprocess
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "bench/dx"))
import audit
from audit import roster
from guard import check_change, check_receipt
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

    def test_incomplete_audit_preserves_freeze_identity(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            config = root / "public.json"
            recorder = ROOT / "bench/meter.py"
            self.lock.update(registration_sha256=REGISTERED, protocol={"meter.py": digest(recorder)})
            config.write_text(json.dumps(self.lock))
            sealed = digest(config)
            # Exercise the missing-aggregate path, without a private bundle or live trials.
            with patch.object(audit, "verify_seal", return_value={}), patch.object(
                audit.subprocess, "run", return_value=subprocess.CompletedProcess([], 2)
            ):
                self.assertFalse(audit.audit(config, [], root / "out", None, None, sealed))
            summary = json.loads((root / "out/summary.json").read_bytes())
            self.assertFalse(summary["measurement_complete"])
            self.assertEqual(summary["freeze_sha256"], sealed)

    def test_receipt_identity_and_order(self):
        locked = {"machine": {"affinity": [1]}, "tools_extra": {"java": "version1"},
                  "platforms": {"Syl": {"revision": "start"}}}
        meta = {"platform": "Syl", "root": str(ROOT), "host": {"tools": {"SYLC": "compiler"}}}
        events = [{"monotonic_ns": 123}]
        receipt = {"platform": "Syl", "root": str(ROOT), "freeze": "seal",
                   "checked_ns": 122, "start": locked["platforms"]["Syl"],
                   "machine": {**locked["machine"], **meta["host"]}, "tools": locked["tools_extra"]}
        check_receipt(receipt, meta, events, locked, "seal")
        for key, value in (("freeze", "meter-hash"), ("checked_ns", 124), ("checked_ns", 0),
                           ("platform", "limi"), ("root", "/wrong"), ("start", {}),
                           ("machine", {**receipt["machine"], "affinity": [2]}),
                           ("tools", {"java": "version2"})):
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_receipt({**receipt, key: value}, meta, events, locked, "seal")

    def test_injection_rejects_unrelated_changes(self):
        with tempfile.TemporaryDirectory() as temp:
            before, after = Path(temp) / "before", Path(temp) / "after"
            before.write_bytes(b"index 111..222 100644\n+value = left\n+mode = stable\n")
            after.write_bytes(b"index 111..333 100644\n+value = right\n+mode = stable\n")
            check_change(before, after, "left", "right")
            for bad in (b"+value = other\n+mode = stable\n", b"+value = right\n+mode = extra\n"):
                after.write_bytes(b"index 111..333 100644\n" + bad)
                with self.assertRaises(ValueError):
                    check_change(before, after, "left", "right")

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
