"""Offline pilot seeding checks. No Cargo, model or benchmark execution."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import seed_dependencies


class PilotTarget(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.cache = Path(scratch.name) / "cache"
        self.out = Path(scratch.name) / "new"
        self.out.mkdir()
        self.src = self.cache / "release"
        for folder in ("build", "deps", ".fingerprint", "examples"):
            (self.src / folder).mkdir(parents=True)
            (self.src / folder / "sample").write_bytes(b"original")
        (self.src / "examples/t10_threads").write_bytes(b"old example")
        (self.cache / "report.json").write_bytes(b"old results")

    def copy(self, label, cmd):
        self.assertEqual(label, "seed-dependencies")
        result = subprocess.run(cmd, capture_output=True, text=True)
        if result.returncode and "Operation not supported" in result.stderr:
            self.skipTest("set TMPDIR to a reflink-capable filesystem")
        result.check_returncode()

    def test_only_dependencies_cloned(self):
        seed_dependencies(self.cache, self.out, True, self.copy)
        dest = self.out / "target/release"
        self.assertEqual({p.name for p in dest.iterdir()}, {"build", "deps", ".fingerprint"})
        self.assertFalse((self.out / "report.json").exists())
        tool = dest / "examples/t10_threads"
        self.assertFalse(tool.exists())
        self.assertEqual(str(tool.relative_to(self.out)), "target/release/examples/t10_threads")
        self.assertEqual((dest / "deps/sample").read_bytes(), b"original")
        (dest / "deps/sample").write_bytes(b"changed")
        self.assertEqual((self.src / "deps/sample").read_bytes(), b"original")
        with self.assertRaises(FileExistsError):
            seed_dependencies(self.cache, self.out, True, self.copy)

    def test_reject_nonpilot_incomplete_or_redirected(self):
        with self.assertRaisesRegex(ValueError, "--pilot"):
            seed_dependencies(self.cache, self.out, False, self.copy)
        with self.assertRaisesRegex(ValueError, "separate"):
            seed_dependencies(self.cache, self.cache / "release/deps/new", True, self.copy)
        (self.src / "deps").rename(self.src / "other")
        with self.assertRaisesRegex(ValueError, "release cache"):
            seed_dependencies(self.cache, self.out, True, self.copy)
        (self.src / "deps").symlink_to("other")
        with self.assertRaisesRegex(ValueError, "release cache"):
            seed_dependencies(self.cache, self.out, True, self.copy)
        self.assertFalse((self.out / "target").exists())

    def test_no_cache(self):
        seed_dependencies(None, self.out, False, self.copy)
        self.assertFalse((self.out / "target").exists())


if __name__ == "__main__":
    unittest.main()
