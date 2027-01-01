"""Exercise release checks without changing the working tree or any Git refs."""

import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/choice"))
import snapshot


class SnapshotTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_reject_other_candidate_and_missing_reference(self):
        for selected, other in (("B", "C"), ("C", "B")):
            root = self.root / selected
            for path in (*snapshot.COMMON, *snapshot.CANDIDATES[selected]):
                file = root / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
            snapshot.audit(root, selected)
            leak = root / snapshot.RESIDUE[other][0]
            leak.symlink_to("missing")
            with self.assertRaisesRegex(ValueError, "unexpected"):
                snapshot.audit(root, selected)
            leak.unlink()
            (root / "cpu-lab/tests/oracle/machine_test.py").unlink()
            with self.assertRaisesRegex(ValueError, "missing"):
                snapshot.audit(root, selected)

    def test_restore_and_reject_tampering(self):
        manifest = {}
        for name in ("base", "freeze"):
            path = self.root / (name + ".tar")
            files = snapshot.BASE if name == "base" else (
                *snapshot.COMMON, *snapshot.COMPARISON,
                *snapshot.CANDIDATES["B"], *snapshot.CANDIDATES["C"],
            )
            with tarfile.open(path, "w") as archive:
                for file in files:
                    archive.addfile(tarfile.TarInfo(file))
            manifest[name] = dict(sha256=hashlib.sha256(path.read_bytes()).hexdigest())
        data = json.dumps(manifest).encode()
        (self.root / "sources.json").write_bytes(data)
        lock = hashlib.sha256(data).hexdigest()
        out = self.root / "restored"
        snapshot.restore(self.root, lock, out)
        self.assertTrue((out / "freeze/cpu-lab/tools/matrix/run.py").is_file())
        self.assertTrue((out / "base/Cargo.lock").is_file())
        with self.assertRaises(FileExistsError):
            snapshot.restore(self.root, lock, out)
        failed = self.root / "bad"
        with self.assertRaisesRegex(ValueError, "wrong source manifest"):
            snapshot.restore(self.root, "0" * 64, failed)
        with (self.root / "freeze.tar").open("ab") as stream:
            stream.write(b"extra")
        with self.assertRaisesRegex(ValueError, "changed freeze archive"):
            snapshot.restore(self.root, lock, failed)
        self.assertFalse(failed.exists())

    def test_reject_incomplete_comparison(self):
        path = self.root / "partial.tar"
        with tarfile.open(path, "w") as archive:
            for file in (*snapshot.COMMON, *snapshot.CANDIDATES["C"], *snapshot.COMPARISON):
                archive.addfile(tarfile.TarInfo(file))
        with tarfile.open(path) as archive:
            with self.assertRaisesRegex(ValueError, "profiles/b"):
                snapshot.check_archive(archive, "freeze")


if __name__ == "__main__":
    unittest.main()
