import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO = "https://github.com/example/workspace"
EXAMPLE = "examples/tutorial #1.syl"
HISTORY = f"""# Changelog

## [Unreleased]

## `cli` - [1.1.0]({REPO}/compare/cli-v1.0.0...cli-v1.1.0) - 2026-01-02

- Support signed words.

## `cli` - [1.0.0]({REPO}/releases/tag/cli-v1.0.0) - 2026-01-01

- Initial CLI.
"""


class ReleaseNotesTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.script = self.root / "scripts/release_notes.py"
        self.script.parent.mkdir()
        shutil.copyfile(ROOT / "scripts/release_notes.py", self.script)
        self.input = self.root / "docs/release-notes.json"
        self.output = self.root / "docs/upgrade.md"
        self.input.parent.mkdir()
        self.example = self.root / EXAMPLE
        self.example.parent.mkdir()
        self.example.write_bytes(b"cell Example() {}\n")

        (self.root / "Cargo.toml").write_text(f"""
[workspace]
members = ["cli", "sim", "lib", "private"]
[workspace.package]
version = "2.3.4"
repository = "{REPO}"
""")
        for name in ("cli", "sim", "lib", "private"):
            crate = self.root / name
            crate.mkdir()
            private = "publish = false" if name == "private" else ""
            (crate / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion.workspace = true\n{private}\n'
            )
        (self.root / "release-plz.toml").write_text("""
[workspace]
changelog_path = "CHANGELOG.md"
[[package]]
name = "sim"
changelog_path = "sim/CHANGELOG.md"
""")
        self.log = self.root / "CHANGELOG.md"
        self.log.write_text(HISTORY)
        (self.root / "sim/CHANGELOG.md").write_text(
            "## [Unreleased]\n\n## `sim` - [1.0.0] - 2026-01-02\n"
        )
        self.task = {
            "task": "Inspect a signed word",
            "change": "The CLI displays `signed` values.",
            "limitation": "The example uses four bits.",
            "action": "Review the sign bit.",
            "packages": ["cli", "sim"],
            "examples": [EXAMPLE],
            "prs": [15, 16],
        }
        self.data = {"schema_version": 1, "version": "2.3.4", "tasks": [self.task]}
        self.write_input()

    def write_input(self, **changes):
        self.input.write_text(json.dumps(self.data | changes), encoding="utf-8")

    def cli(self, *args, error=None):
        result = subprocess.run(
            [sys.executable, "-I", "-B", self.script, *args],
            cwd=self.input.parent,
            capture_output=True,
            text=True,
            timeout=10,
        )
        if error is None:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(error, result.stderr)
            self.assertNotIn("Traceback", result.stderr)

    def test_generates_tasks_package_index_and_local_history_without_rewriting_inputs(self):
        self.write_input(tasks=[self.task, self.task | {"task": "Use simulation", "packages": ["sim"]}])
        before = {file: file.read_bytes() for file in self.root.rglob("*") if file.is_file()}
        self.cli("--check", error="stale")
        self.assertFalse(self.output.exists())
        self.cli()
        notes = self.output.read_text(encoding="utf-8")
        for text in (
            "**Unreleased** · Workspace version `2.3.4`",
            *[self.task[field] for field in ("task", "change", "limitation", "action")],
            f"[#15]({REPO}/pull/15)",
            "[1.1.0](../CHANGELOG.md#cli---110---2026-01-02)",
            "[1.0.0](../CHANGELOG.md#cli---100---2026-01-01)",
            "| `sim` | [1](#task-1), [2](#task-2) | [1.0.0](../sim/CHANGELOG.md#sim---100---2026-01-02)",
            "| `lib` | — | No entry |",
            "(../examples/tutorial%20%231.syl)",
        ):
            self.assertIn(text, notes)
        self.assertNotIn("private", notes)
        self.assertEqual(notes.count(hashlib.sha256(self.example.read_bytes()).hexdigest()), 1)
        self.cli("--check")
        self.cli()
        self.assertEqual(self.output.read_bytes(), notes.encode())
        self.assertEqual(before, {file: file.read_bytes() for file in before})

    def test_rejects_missing_or_stale_examples_without_overwriting(self):
        self.cli()
        before = self.output.read_bytes()
        self.example.write_bytes(b"other\n")
        self.cli("--check", error="stale")
        self.example.unlink()
        self.cli(error="missing file")
        self.assertEqual(self.output.read_bytes(), before)

    def test_checks_schema_and_version_before_writing(self):
        for changes, error in (
            ({"version": "1.0.0"}, "expected workspace version 2.3.4"),
            ({"schema_version": True}, "schema_version"),
            ({"schema_version": 2}, "schema_version"),
            ({"tasks": []}, "non-empty task list"),
            ({"tasks": [self.task, self.task]}, "duplicate task"),
            ({"extra": []}, "expected schema_version"),
        ):
            with self.subTest(changes=changes):
                self.write_input(**changes)
                self.cli(error=error)
        self.input.write_text('{"version": "2.3.4", "version": "2.3.4"}')
        self.cli(error="duplicate field")
        self.write_input()
        (self.root / "cli/Cargo.toml").write_text('[package]\nname = "cli"\nversion = "2.3.5"')
        self.cli(error="cli: expected workspace version")
        self.assertFalse(self.output.exists())

    def test_rejects_invalid_or_ambiguous_task_metadata(self):
        for changes, error in (
            ({"limitation": "  "}, "limitation"),
            ({"action": "one\ntwo"}, "action"),
            ({"actions": "wrong field"}, "unknown field"),
            ({"packages": []}, "publishable workspace packages"),
            ({"packages": ["private"]}, "publishable workspace packages"),
            ({"packages": ["typo"]}, "publishable workspace packages"),
            ({"packages": ["cli", "cli"]}, "duplicate packages"),
            ({"prs": [0]}, "positive PR numbers"),
            ({"prs": [True]}, "invalid prs"),
            ({"examples": ["Cargo.toml"]}, "paths under examples/"),
            ({"examples": ["examples/../Cargo.toml"]}, "invalid path"),
            ({"examples": ["examples/..\\Cargo.toml"]}, "invalid path"),
        ):
            with self.subTest(changes=changes):
                self.write_input(tasks=[self.task | changes])
                self.cli(error=error)

    def test_rejects_anonymous_duplicate_misrouted_and_mislabeled_history(self):
        for content, error in (
            (HISTORY.replace("`cli` - ", ""), "expected a package"),
            (HISTORY + HISTORY, "duplicate cli 1.1.0"),
            (HISTORY.replace("`cli`", "`sim`"), "unexpected or duplicate sim"),
            (HISTORY.replace("cli-v1.0.0)", "sim-v1.0.0)"), "expected a link for cli-v1.0.0"),
        ):
            with self.subTest(error=error):
                self.log.write_text(content)
                self.cli(error=error)

    def test_refuses_to_overwrite_unmanaged_notes(self):
        self.output.write_bytes(b"Hand-written notes\n")
        self.cli(error="unmanaged")
        self.assertEqual(self.output.read_bytes(), b"Hand-written notes\n")

    def test_rejects_symlinks_for_both_examples_and_output(self):
        try:
            self.output.symlink_to(self.input)
        except OSError as error:
            self.skipTest(f"cannot create symbolic links on this host: {error}")
        before = self.input.read_bytes()
        self.cli(error="symlink")
        self.output.unlink()
        self.example.unlink()
        self.example.symlink_to(self.input)
        self.cli(error="symlink")
        self.assertEqual(self.input.read_bytes(), before)

    def install(self, target="x86_64-unknown-linux-gnu"):
        self.package = self.root / "toolchain"
        self.manifest = self.package / "manifest.json"
        self.args = ["--toolchain", self.package]
        suffix = ".exe" if "windows" in target else ""
        files = {
            "INSTALL.txt": b"Syl 2.3.4 offline installation\n",
            f"bin/sylc{suffix}": b"compiler",
            f"bin/syl_lsp{suffix}": b"language server",
            "examples/increment.syl": b"increment",
            "examples/onboarding/skid.syl": b"skid",
            EXAMPLE: self.example.read_bytes(),
        }
        for name, content in files.items():
            path = self.package / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
        (self.root / "scripts/toolchain").mkdir()
        (self.root / "scripts/toolchain/increment.syl").write_bytes(b"increment")
        (self.root / "examples/std").mkdir()
        (self.root / "examples/std/skid.syl").write_bytes(b"skid")
        self.inventory = {
            "schema_version": 1,
            "version": "2.3.4",
            "target": target,
            "embedded_std_sha256": {"skid.syl": hashlib.sha256(b"skid").hexdigest()},
            "files_sha256": {name: hashlib.sha256(data).hexdigest() for name, data in files.items()},
        }
        self.manifest.write_text(json.dumps(self.inventory))

    def test_checks_cross_target_packages_without_running_binaries(self):
        self.install("x86_64-pc-windows-msvc")
        self.cli(*self.args)
        self.cli("--check", *self.args)
        (self.package / "bin/sylc.exe").write_bytes(b"broken")
        self.cli("--check", *self.args, error="hash mismatch for bin/sylc.exe")

    def test_rejects_wrong_package_versions_and_manifest_paths_before_generation(self):
        self.install()
        files = self.inventory["files_sha256"]
        for changes, error in (
            ({"version": "1.0.0"}, "expected workspace version 2.3.4"),
            ({"files_sha256": {}}, "missing toolchain binaries"),
            ({"files_sha256": files | {"../Cargo.toml": "invalid"}}, "invalid path"),
            ({"embedded_std_sha256": {}}, "embedded standard library"),
        ):
            with self.subTest(error=error):
                self.manifest.write_text(json.dumps(self.inventory | changes))
                self.cli(*self.args, error=error)
        bad = b"Syl 1.0.0 offline installation\n"
        (self.package / "INSTALL.txt").write_bytes(bad)
        files["INSTALL.txt"] = hashlib.sha256(bad).hexdigest()
        self.manifest.write_text(json.dumps(self.inventory))
        self.cli(*self.args, error="expected installation guide for Syl 2.3.4")
        self.assertFalse(self.output.exists())

    def test_checks_both_installed_and_source_example_bytes(self):
        self.install()
        self.cli(*self.args)
        installed = self.package / EXAMPLE
        installed.write_bytes(b"changed")
        self.cli("--check", *self.args, error=f"hash mismatch for {EXAMPLE}")
        self.inventory["files_sha256"][EXAMPLE] = hashlib.sha256(b"changed").hexdigest()
        self.manifest.write_text(json.dumps(self.inventory))
        self.cli("--check", *self.args, error=f"differs from this checkout: {EXAMPLE}")
        del self.inventory["files_sha256"][EXAMPLE]
        self.manifest.write_text(json.dumps(self.inventory))
        self.cli("--check", *self.args, error="examples do not match files_sha256")


if __name__ == "__main__":
    unittest.main()
