"""Installation preflight. No compiler or specific package manager required."""
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_test import digest, selected_binding


class BindingTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.args = SimpleNamespace(binding_set=root, lab=root / "lab", compiler_sha="compiler", sylc="sylc")
        self.package = root / "ooo-p"
        self.src = self.package / "src"
        for name in ("bindings/p0.syl", "bindings/extra.syl", "cores/ooo/p.syl"):
            path = self.src / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        self.instance = self.package / "instance.json"
        self.instance.write_text(json.dumps(dict(module="PInstalled",
            parameters={"RF": "1", "GEN_BITS": "30", "LATENCY": "3"})))
        for name in ("syl.lock", "syl.toml"):
            (self.package / name).write_text(name)
        self.files = {p.relative_to(self.package).as_posix(): digest(p)
                      for p in self.src.rglob("*.syl")}
        record = dict(kind="syl.nativeAssembly", profile="P", compiler_sha256="compiler",
                      dependencies={}, sources=self.files, instance=json.loads(self.instance.read_text()))
        (self.package / "assembly.json").write_text(json.dumps(record))

    def test_no_fallback(self):
        with self.assertRaisesRegex(ValueError, "missing installed input"):
            selected_binding(self.args, "ooo-wrap")
        (self.package / "assembly.json").unlink()
        with self.assertRaisesRegex(ValueError, "assembly.json"):
            selected_binding(self.args, "ooo-p")

    def test_stale_source(self):
        (self.src / "bindings/extra.syl").write_text("changed")
        with self.assertRaisesRegex(ValueError, "stale"):
            selected_binding(self.args, "ooo-p")

    @patch("run_test.subprocess.check_output", return_value=b"{}")
    def test_assembly_manifest(self, check):
        self.assertEqual(selected_binding(self.args, "ooo-p")[0], self.src)
        check.return_value = b'{"stale":true}'
        with self.assertRaisesRegex(ValueError, "lock"):
            selected_binding(self.args, "ooo-p")
        self.args.compiler_sha = "other"
        with self.assertRaisesRegex(ValueError, "compiler"):
            selected_binding(self.args, "ooo-p")

    def test_profile_mismatch(self):
        self.package.rename(self.package.with_name("ooo-wrap"))
        with self.assertRaisesRegex(ValueError, "parameter"):
            selected_binding(self.args, "ooo-wrap")


if __name__ == "__main__":
    unittest.main()
