"""Check evidence rejection without starting nested builds."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/release"))
import gates


class Evidence(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.out = Path(scratch.name)
        self.groups = ("preflight",)
        self.head = "a" * 40
        steps = []
        for name, argv in gates.plan(self.groups):
            log = self.out / (name + ".log")
            log.write_text(name)
            steps.append(dict(step=name, argv=argv, exit=0, sha256=gates.digest(log)))
        self.data = dict(base=gates.BASE, head=self.head, groups=self.groups, steps=steps)

    def check(self):
        (self.out / "results.json").write_text(json.dumps(self.data))
        gates.verify(self.out, self.groups, self.head)

    def test_complete(self):
        self.check()
        with self.assertRaisesRegex(ValueError, "selection"):
            gates.verify(self.out, gates.GROUPS, self.head)

    def test_truncated(self):
        self.data["steps"].pop()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.check()

    def test_failed(self):
        self.data["steps"][0]["exit"] = 1
        with self.assertRaisesRegex(ValueError, "failed"):
            self.check()

    def test_changed_command(self):
        self.data["steps"][0]["argv"].remove("--pinned")
        with self.assertRaisesRegex(ValueError, "unexpected"):
            self.check()

    def test_changed_log(self):
        (self.out / "tools.log").write_text("different")
        with self.assertRaisesRegex(ValueError, "changed"):
            self.check()

    def test_stale_revision(self):
        self.data["head"] = "b" * 40
        with self.assertRaisesRegex(ValueError, "revision"):
            self.check()


if __name__ == "__main__":
    unittest.main()
