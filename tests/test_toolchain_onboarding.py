import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


package = module("package_toolchain", "scripts/package_toolchain.py")
demo = module("onboarding", "examples/onboarding/run.py")


class OnboardingTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="syl tutorial [test] ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve() / "installation"
        self.out = self.root.parent / "first run"
        self.version = "2.3.4"
        files = package.onboarding_files(ROOT)
        files["INSTALL.txt"] = package.installation(self.version, "syl-test")
        for tool in ("sylc", "syl_lsp"):
            files[f"bin/{tool}{demo.EXE}"] = tool.encode()
        for name, data in files.items():
            dest = self.root / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
        self.manifest = {
            "schema_version": 1,
            "target": "test",
            "version": self.version,
            "rustc": "rustc test",
            "embedded_std_sha256": {"skid.syl": package.digest(files[demo.SKID])},
            "files_sha256": {name: package.digest(data) for name, data in files.items()},
        }
        self.save()

    def save(self):
        demo.write(self.root / "manifest.json", self.manifest)

    def reject_before_running(self, message):
        with patch.object(subprocess, "run") as child:
            with self.assertRaisesRegex(ValueError, message):
                demo.exercise(self.root, self.out)
            child.assert_not_called()
        self.assertFalse(self.out.exists())

    def test_staged_inputs_and_guide_follow_the_workspace_version(self):
        data, firmware = demo.verify_installation(self.root)
        self.assertEqual(data, self.manifest)
        guide = (self.root / "INSTALL.txt").read_bytes()
        self.assertIn(b"examples/onboarding/run.py --out-dir first-run", guide)
        self.assertIn(b"sylc replay examples/verification/backpressure_test.syl --case case.json --json", guide)
        self.assertEqual(firmware["image_sha256"], demo.digest(self.root / "examples/onboarding/firmware.hex"))
        self.assertFalse((self.root / "examples/std").exists())

    def test_packaging_rejects_stale_firmware_even_if_the_cli_version_is_unchanged(self):
        std = self.root / "examples/std"
        std.mkdir()
        (std / "skid.syl").write_bytes((self.root / demo.SKID).read_bytes())
        for name in ("examples/rv32/firmware/demo.c", "examples/onboarding/firmware.hex"):
            with self.subTest(name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.assertRaisesRegex(ValueError, "Rebuild the RV32 demo ROM"):
                    package.onboarding_files(self.root)
                path.write_bytes(original)

    def test_modified_installation_is_rejected_before_running_the_tools(self):
        for name in (demo.SKID, demo.PLAN, f"bin/sylc{demo.EXE}", "examples/onboarding/firmware.hex"):
            with self.subTest(name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original + b"changed")
                self.reject_before_running("Package checksum mismatch")
                path.write_bytes(original)

    def test_guide_library_and_archived_source_must_match(self):
        self.manifest["version"] = "2.3.5"
        self.save()
        self.reject_before_running("Guide version mismatch")
        self.manifest["embedded_std_sha256"]["skid.syl"] = "0" * 64
        self.save()
        self.reject_before_running("SkidBuffer source mismatch")

    def test_manifest_cannot_redirect_inputs_outside_the_installation(self):
        outside = self.root.parent / "elsewhere.syl"
        outside.write_bytes(b"")
        self.manifest["files_sha256"]["../elsewhere.syl"] = demo.digest(outside)
        self.save()
        self.reject_before_running("Invalid path")

    def test_nearby_projects_and_disk_libraries_do_not_change_the_result(self):
        manifest = self.root.parent / "syl.toml"
        manifest.write_text("[")
        self.reject_before_running("outside the project")
        manifest.unlink()
        (self.root / "share/syl/std").mkdir(parents=True)
        self.reject_before_running("standard library")

    def test_existing_output_is_never_overwritten(self):
        self.out.mkdir()
        report = self.out / "report.json"
        report.write_bytes(b"keep")
        with self.assertRaisesRegex(ValueError, "new directory"):
            demo.exercise(self.root, self.out)
        self.assertEqual(report.read_bytes(), b"keep")

    def test_wrong_binary_version_fails_before_the_first_design(self):
        with patch.object(subprocess, "run") as child:
            child.return_value = subprocess.CompletedProcess([], 0, b"sylc 9.0.0\n")
            with self.assertRaisesRegex(ValueError, "Wrong version of sylc"):
                demo.exercise(self.root, self.out)
        report = demo.document(self.out / "report.json")
        self.assertEqual(report["status"], "FAIL")
        self.assertEqual(report["commands"], [])

    def test_instances_must_match_the_installed_compiler_and_sources(self):
        self.out.mkdir()
        exercise = demo.Exercise(self.root, self.out, self.manifest)
        instance = {
            "schema_version": 1, "tool_version": self.version,
            "mode": "concrete", "module": "SkidBuffer", "parameters": {"T_WIDTH": "8"},
            "inputs": [{"path": demo.SKID, "sha256": self.manifest["files_sha256"][demo.SKID]}],
        }
        selected = (demo.SKID, "SkidBuffer", {"T_WIDTH": "8"})
        exercise.verify_instance(instance, *selected)
        for change in ({"tool_version": "0.0.1"}, {"mode": "template"}, {"parameters": {}},
                       {"inputs": [{"path": demo.SKID, "sha256": "0" * 64}]}):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "Wrong"):
                exercise.verify_instance(instance | change, *selected)

    def test_an_unrelated_error_cannot_count_as_reproducing_the_fault(self):
        self.out.mkdir()
        exercise = demo.Exercise(self.root, self.out, self.manifest)
        diagnostics = json.dumps({"schema_version": 1, "diagnostics": [{"code": "E_CLI"}]}).encode()
        with patch.object(subprocess, "run") as child:
            child.return_value = subprocess.CompletedProcess([], 1, b"", diagnostics)
            with self.assertRaisesRegex(ValueError, "E_CLI"):
                exercise.run("replay", "sim", "test.syl", error="E_SIM")
        self.assertEqual((self.out / "logs/replay.diagnostics.json").read_bytes(), diagnostics)
