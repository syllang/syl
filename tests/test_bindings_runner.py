import contextlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location(
    "test_bindings", Path(__file__).resolve().parents[1] / "scripts" / "test_bindings.py"
)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)


def python_report(group="RealSimTests", result="OK"):
    return f"test_value (test_design.{group}.test_value) ... ok\nRan 1 test in 0.1s\n\n{result}\n"


def rust_report(target="rust_live_test", passed=1, ignored=0):
    return (
        f"    Running tests/{target}.rs (bindings/rust/target/debug/deps/{target}-123)\n"
        f"test result: ok. {passed} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out\n"
    )


def scala_report(passed=1, total=1, group="RealSimTests"):
    return (
        f"syltest.{group}:\n  + run a design 0.1s\n"
        f"[info] Passed: Total {total}, Failed 0, Errors 0, Passed {passed}\n"
    )


class BindingRunnerTests(unittest.TestCase):
    def test_default_and_selected_suites(self):
        with patch.dict(os.environ, SYL_REQUIRE_FORMAL="0", SYLC="from-env"):
            args = runner.arguments([])
            self.assertEqual(args.languages, ["python", "rust", "scala"])
            self.assertFalse(args.formal)
            self.assertEqual(args.sylc, "from-env")
            args = runner.arguments(["--rust", "--python", "--rust", "--sylc", "chosen", "--formal"])
            self.assertEqual(args.languages, ["rust", "python"])
            self.assertEqual(args.sylc, "chosen")
            self.assertTrue(args.formal)
        with patch.dict(os.environ, SYL_REQUIRE_FORMAL="1"):
            self.assertTrue(runner.arguments([]).formal)
        with patch.dict(os.environ, SYL_REQUIRE_FORMAL="yes"), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                runner.arguments([])

    def test_missing_prerequisites_never_turn_into_skips(self):
        with patch.dict(os.environ, SYL_REQUIRE_FORMAL="0"), patch.object(runner.shutil, "which", return_value=None):
            runner.preflight(runner.arguments(["--python", "--sylc", "compiler"]))
            for option, tool in [("--scala", "sbt"), ("--rust", "cargo"), ("--formal", "z3")]:
                with self.subTest(option=option), self.assertRaisesRegex(RuntimeError, tool):
                    runner.preflight(runner.arguments(["--python", option, "--sylc", "compiler"]))
            with self.assertRaisesRegex(RuntimeError, "compiler"):
                runner.compiler("compiler")

    def test_cargo_artifact_path_respects_custom_target_directory(self):
        output = '{"reason":"build-finished"}\n{"executable":"/tmp/a b/sylc","target":{"name":"sylc"}}\n'
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, stdout=output)) as run:
            self.assertEqual(runner.compiler(None), "/tmp/a b/sylc")
            self.assertIn("--locked", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["cwd"], runner.ROOT)

    def test_every_child_gets_the_same_compiler_and_formal_setting(self):
        with patch.object(subprocess, "run") as run, contextlib.redirect_stdout(io.StringIO()):
            run.return_value = subprocess.CompletedProcess([], 0, stdout=python_report())
            runner.run("python", sys.executable, False)
            self.assertEqual(run.call_args.kwargs["env"]["SYL_REQUIRE_FORMAL"], "0")
            self.assertEqual(run.call_args.kwargs["env"]["SYLC"], sys.executable)
            self.assertEqual(run.call_args.kwargs["env"]["PYTHONPATH"], str(runner.ROOT / "bindings/python/src"))
            run.return_value = subprocess.CompletedProcess([], 0, stdout=rust_report() + rust_report("rust_formal_test"))
            runner.run("rust", sys.executable, True)
            self.assertIn("live-tests,formal-tests", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["env"]["SYL_REQUIRE_FORMAL"], "1")
            self.assertEqual(run.call_args.kwargs["env"]["SYLC"], sys.executable)
            run.return_value = subprocess.CompletedProcess([], 1, stdout=scala_report())
            with self.assertRaises(subprocess.CalledProcessError):
                runner.run("scala", sys.executable, True)
            self.assertEqual(run.call_args.kwargs["cwd"], runner.ROOT / "bindings/scala")
            self.assertIn("testFull", run.call_args.args[0])

    def test_no_tests_missing_integration_or_skipped_tests_cannot_pass(self):
        for lang, incomplete, skipped in [
            ("python", python_report("StubTests"), python_report(result="OK (skipped=1)")),
            ("rust", rust_report(passed=0) + rust_report("other"), rust_report(ignored=1)),
            ("scala", scala_report(0, 0), scala_report(1, 2)),
        ]:
            for report in ("", incomplete, skipped):
                with self.subTest(lang=lang, report=report), self.assertRaises(RuntimeError):
                    runner.check_report(lang, report, False)

    def test_formal_mode_checks_for_solver_tests(self):
        for lang, live, formal in [
            ("python", python_report(), python_report("RealFormalTests")),
            ("rust", rust_report(), rust_report("rust_formal_test")),
            ("scala", scala_report(), scala_report(group="RealFormalTests")),
        ]:
            with self.subTest(lang=lang):
                runner.check_report(lang, live, False)
                with self.assertRaises(RuntimeError):
                    runner.check_report(lang, live, True)
                runner.check_report(lang, live + formal, True)

    def test_scala_requires_a_passing_case_in_each_real_suite(self):
        for inactive in (
            "syltest.RealFormalTests:\n",
            "syltest.RealFormalTestsMock:\n  + mock 0.1s\n",
            "[info] compiling RealFormalTests\n",
        ):
            with self.subTest(inactive=inactive), self.assertRaisesRegex(RuntimeError, "RealFormalTests"):
                runner.check_report("scala", inactive + scala_report(), True)
