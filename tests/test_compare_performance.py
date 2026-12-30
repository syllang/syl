import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "compare_performance.py"
SPEC = importlib.util.spec_from_file_location("compare_performance", SCRIPT)
assert SPEC and SPEC.loader
perf = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(perf)


def measurements():
    lines = []
    for kind, keys in perf.METRICS.items():
        for count in ((50, 100) if kind.startswith("SCALE") else (None,)):
            row = {"profile": "release"}
            if count:
                row["file_count"] = count
            for key in keys:
                n = 21 if key.startswith("repeat_") else 7
                row[key + "_us"] = {"n": n, "p50": 0, "p95": 0, "samples_ns": [999] * n}
            lines.append(f"test ... SYL_PERF_{kind} {json.dumps(row)}")
    return "\n".join(lines)


class PerfReportTests(unittest.TestCase):
    def test_parser_requires_every_group_and_valid_release_samples(self):
        log = measurements()
        records = perf.parse_tests(log)
        self.assertEqual(len(records), 6)
        self.assertIn("SCALE_EMIT_100", records)
        for invalid in (
            log.split("\n", 1)[1], log + "\n" + log.split("\n")[0],
            log.replace("release", "debug", 1), log.replace('"n": 7', '"n": 6', 1),
            log.replace('"p95": 0', '"p95": 1', 1), log.replace("999", "-1", 1),
        ):
            with self.subTest(invalid=invalid[:100]), self.assertRaises(ValueError):
                perf.parse_tests(invalid)

    def test_medians_of_rounds_and_submicrosecond_values(self):
        self.assertEqual(perf.rank([5, 1, 9, 3], 50), 5)
        stats = perf.percentiles([[100, 100, 50000], [2000, 5000, 5000]])
        self.assertEqual(stats["p50_range_us"], [0.1, 5])
        self.assertEqual(stats["p50_us"], 2.55)
        self.assertEqual(stats["p95_us"], 27.5)
        values = {"baseline": [[100]], "candidate": [[120]]}
        self.assertEqual(perf.comparison(values, True)["p50_delta_pct"], 20)
        self.assertIsNone(perf.comparison(values, False)["p50_delta_pct"])
        values["baseline"] = [[0]]
        self.assertIsNone(perf.comparison(values, True)["p50_delta_pct"])

    def test_summary_separates_own_inputs_and_marks_output_changes(self):
        record = perf.parse_tests(measurements())
        cli = {side: {"samples_ns": [100, 800, 500], "output": side} for side in perf.SIDES}
        data = {"rust": [dict.fromkeys(perf.SIDES, record)], "cli": {"emit_mvp": cli}}
        result = perf.summarize(data, True)
        self.assertEqual(len(result), 18)
        self.assertEqual(result["session.repeat_ide"]["baseline"]["p50_us"], 0.999)
        self.assertFalse(result["cli.emit_mvp"]["same_output"])
        own = perf.summarize(data, False)
        self.assertEqual(set(own), {"session.cold_mvp_hwir", "emit.cold_mvp_emit", "cli.emit_mvp"})
        self.assertTrue(all(item["p50_delta_pct"] is None for item in own.values()))

    def test_cargo_uses_reported_paths_and_rejects_unoptimized_targets(self):
        artifact = {
            "reason": "compiler-artifact", "target": {"name": "sylc"},
            "executable": "/alternate/target/sylc",
            "profile": {"test": False, "debug_assertions": False, "opt_level": "3"},
        }
        found, = perf.artifacts(json.dumps(artifact))
        self.assertEqual(found[:2], ("sylc", Path(artifact["executable"])))
        artifact["profile"]["opt_level"] = "0"
        with self.assertRaisesRegex(ValueError, "optimized"):
            list(perf.artifacts(json.dumps(artifact)))

    def test_invalid_counts_fail_before_build_or_output(self):
        for option, count in (("--rounds", "0"), ("--cli-samples", "0"), ("--warmups", "-1")):
            with (
                self.subTest(option=option), patch.object(perf, "compare") as compare,
                patch("sys.stderr", io.StringIO()), patch("sys.stdout", io.StringIO()) as output,
                self.assertRaises(SystemExit) as error,
            ):
                perf.main(["HEAD", option, count])
            self.assertEqual(error.exception.code, 2)
            compare.assert_not_called()
            self.assertEqual(output.getvalue(), "")


class PerfWorkloadTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.inputs = dict.fromkeys(perf.SIDES, self.root)
        self.programs = {side: {"sylc": side} for side in perf.SIDES}

    def test_extra_source_roots_are_pinned_and_conflicting_bindings_fail(self):
        for name in ("examples/mvp", "examples/std", "main", "extension"):
            folder = self.root / name
            folder.mkdir(parents=True)
            (folder / "test.syl").write_text("cell Example() {}")
        roots = [(self.root / name, Path("product")) for name in ("main", "extension")]
        inventory = perf.copy_inputs(self.root, self.root / "out", extra=roots)
        self.assertEqual(inventory["product/test.syl"], perf.sha(b"cell Example() {}"))
        self.assertEqual(len(inventory), 3)
        (self.root / "extension/test.syl").write_text("cell Other() {}")
        with self.assertRaisesRegex(ValueError, "conflicting"):
            perf.copy_inputs(self.root, self.root / "diff", extra=roots)
        with self.assertRaisesRegex(ValueError, "invalid input prefix"):
            perf.copy_inputs(self.root, self.root / "bad", extra=[(self.root, Path(".."))])

    @unittest.skipUnless(sys.platform.startswith("linux"), "report includes Linux CPU metadata")
    def test_matched_scope_shares_inputs_and_checkout_is_conditional(self):
        def export(revision, path, harness):
            for kind in ("std", "mvp"):
                folder = path / "examples" / kind
                folder.mkdir(parents=True)
                (folder / "test.syl").write_text(revision)
            return {"commit": revision}

        def fake_build(*_args):
            return {"sylc": sys.executable}, {name: {"profile": {}} for name in (*perf.TESTS, "sylc")}

        for candidate, changed in (("a", False), ("b", True)):
            args = SimpleNamespace(
                baseline="a", candidate=candidate, offline=True, rounds=2, warmups=0, cli_samples=1,
            )
            with (
                self.subTest(candidate=candidate),
                patch.object(perf, "export", side_effect=export),
                patch.object(perf, "build", side_effect=fake_build) as build,
                patch.object(perf, "toolchain", return_value={}),
                patch.object(perf, "measure", return_value={}) as measure,
                patch.object(perf, "summarize", return_value={}),
                patch("sys.stderr", io.StringIO()),
            ):
                report = perf.compare(args, self.root / candidate)
            self.assertEqual([call.args[1].name for call in build.call_args_list], ["a", candidate])
            fixed = measure.call_args_list[0].args[1]
            self.assertEqual(fixed["baseline"], fixed["candidate"])
            self.assertEqual(bool(report["inputs"]["changed"]), changed)
            self.assertEqual("checkout" in report["samples"], changed)
            self.assertEqual(measure.call_count, 2 if changed else 1)
            if changed:
                own = measure.call_args_list[1].args[1]
                self.assertNotEqual(own["baseline"], own["candidate"])
                self.assertTrue(measure.call_args_list[1].kwargs["mvp_only"])

    def test_rejects_an_implicit_project_manifest(self):
        (self.root / "syl.toml").touch()
        with self.assertRaisesRegex(ValueError, "TMPDIR"):
            perf.compare(None, self.root / "inside")

    def test_rejects_different_toolchains_before_building(self):
        args = SimpleNamespace(baseline="left", candidate="right")
        with (
            patch.object(perf, "export", return_value={}),
            patch.object(perf, "copy_inputs", return_value={}),
            patch.object(perf, "toolchain", side_effect=[{"rustc": "1"}, {"rustc": "2"}]),
            patch.object(perf, "build") as build,
            self.assertRaisesRegex(ValueError, "toolchains differ"),
        ):
            perf.compare(args, self.root)
        build.assert_not_called()

    def test_build_uses_offline_release_artifacts_from_the_requested_target(self):
        target = self.root / "external"
        target.mkdir()
        records = []
        for name in (*perf.TESTS, "sylc"):
            program = target / name
            program.write_bytes(b"program")
            records.append(json.dumps({
                "reason": "compiler-artifact", "executable": str(program),
                "target": {"name": name}, "profile": {
                    "test": name != "sylc", "debug_assertions": False, "opt_level": "3",
                },
            }))
        results = [
            subprocess.CompletedProcess([], 0, records[0], ""),
            subprocess.CompletedProcess([], 0, "\n".join(records[1:]), ""),
        ]
        with patch.object(perf, "run", side_effect=results) as run:
            binaries, identities = perf.build(self.root / "source", target, offline=True)
        for call in run.call_args_list:
            cmd, cwd, env = call.args
            self.assertTrue({"--offline", "--release", "--locked", "--no-run"} <= set(cmd))
            self.assertEqual(cwd, self.root / "source")
            self.assertEqual(env["CARGO_TARGET_DIR"], str(target))
        (target / "sylc").write_bytes(b"another build")
        self.assertEqual(binaries["sylc"].read_bytes(), b"program")
        self.assertEqual(identities["sylc"]["sha256"], perf.sha(b"program"))

    def test_inventory_detects_edits_additions_and_missing_corpus(self):
        source = self.root / "source"
        for folder in ("mvp", "std"):
            path = source / "examples" / folder
            path.mkdir(parents=True)
            (path / "test.syl").write_text("cell A() {}")
            (path / "readme.md").write_text("Ignored")
        baseline = perf.copy_inputs(source, self.root / "inputs")
        self.assertEqual(len(baseline), 2)
        std = source / "examples/std/test.syl"
        std.write_text("cell B() {}")
        (source / "examples/mvp/second_test.syl").touch()
        candidate = perf.copy_inputs(source, self.root / "new")
        self.assertEqual(perf.differences(baseline, candidate), [
            "examples/mvp/second_test.syl", "examples/std/test.syl",
        ])
        self.assertIn("A()", (self.root / "inputs/examples/std/test.syl").read_text())
        std.unlink()
        with self.assertRaisesRegex(ValueError, "no Syl inputs"):
            perf.copy_inputs(source, self.root / "bad")

    def test_cli_alternates_on_identical_inputs_and_discards_warmup_pairs(self):
        result = subprocess.CompletedProcess([], 0, b"ok", b"")
        timings = [t for end in range(1, 7) for t in (0, end)]
        with (
            patch.object(perf, "run", return_value=result) as run,
            patch.object(perf.time, "perf_counter_ns", side_effect=timings),
        ):
            row = perf.cli_samples(self.programs, self.inputs, ["check", "file"], 2, 1)
        self.assertEqual(row["baseline"]["samples_ns"], [4, 5])
        self.assertEqual(row["candidate"]["samples_ns"], [3, 6])
        for call in run.call_args_list:
            cmd, cwd, env = call.args
            self.assertEqual(cwd, self.root)
            self.assertEqual(cmd[1:], ["check", "file", "--std-root", "examples/std"])
            self.assertEqual(env["SYL_STD_ROOT"], str(cwd / "examples/std"))
            self.assertEqual(env["SYL_PERF_WORKSPACE"], str(cwd))

    def test_cli_failure_is_not_a_timing_sample(self):
        binaries = dict.fromkeys(perf.SIDES, {"sylc": sys.executable})
        with self.assertRaises(subprocess.CalledProcessError) as failed:
            perf.cli_samples(binaries, self.inputs, ["-c", "raise SystemExit(13)"], 1, 0)
        self.assertEqual(failed.exception.returncode, 13)

    def test_cli_empty_and_inconsistent_results_fail(self):
        for outputs in ((b"",), (b"module a", b"module a", b"module b")):
            results = [subprocess.CompletedProcess([], 0, value, b"") for value in outputs]
            with self.subTest(outputs=outputs), patch.object(perf, "run", side_effect=results):
                with self.assertRaisesRegex(ValueError, "output"):
                    perf.cli_samples(self.programs, self.inputs, ["emit", "file"], 1, 1)


if __name__ == "__main__":
    unittest.main()
