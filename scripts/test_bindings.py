#!/usr/bin/env python3
"""Test the Syl verification SDKs against a single compiler from this checkout."""

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
LANGUAGES = ("python", "rust", "scala")


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__, epilog="Run all three languages by default or select a subset.")
    parser.add_argument("--sylc", default=os.getenv("SYLC"),
                        help="compiler path (defaults to SYLC, then a locked Cargo build)")
    parser.add_argument("--formal", action="store_true",
                        help="also require real solver tests (or set SYL_REQUIRE_FORMAL=1)")
    for language in LANGUAGES:
        parser.add_argument("--" + language, action="append_const", const=language, dest="languages",
                            help=f"run the {language.capitalize()} suite")
    args = parser.parse_args(argv)
    setting = os.getenv("SYL_REQUIRE_FORMAL", "0")
    if setting not in ("0", "1"):
        parser.error("SYL_REQUIRE_FORMAL must be 0 or 1")
    args.formal |= setting == "1"
    args.languages = list(dict.fromkeys(args.languages or LANGUAGES))
    return args


def compiler(binary):
    if binary is not None:
        path = shutil.which(os.path.expanduser(binary))
        if not path:
            raise RuntimeError(f"could not run sylc from {binary!r}")
        return str(Path(path).resolve())

    command = ["cargo", "build", "--locked", "-p", "sylc", "--bin", "sylc",
               "--message-format=json-render-diagnostics"]
    build = subprocess.run(command, cwd=ROOT, check=True, text=True, stdout=subprocess.PIPE)
    for line in build.stdout.splitlines():
        artifact = json.loads(line)
        if artifact.get("executable") and artifact["target"]["name"] == "sylc":
            return artifact["executable"]
    raise RuntimeError("Cargo did not produce sylc")


def preflight(args):
    required = set()
    if args.sylc is None or "rust" in args.languages:
        required.add("cargo")
    if "scala" in args.languages:
        required.update(("java", "sbt"))
    if args.formal:
        required.update(("sby", "yosys", "yosys-smtbmc", "z3"))
    missing = sorted(tool for tool in required if not shutil.which(tool))
    if missing:
        raise RuntimeError("missing tools on PATH: " + ", ".join(missing))


def suite(language, formal):
    if language == "python":
        return [sys.executable, "-B", "-m", "unittest", "discover", "-s", "bindings/python/tests",
                "-p", "*test*.py", "-v"]
    if language == "rust":
        features = "live-tests,formal-tests" if formal else "live-tests"
        return ["cargo", "test", "--locked", "--color", "never",
                "--manifest-path", "bindings/rust/Cargo.toml", "--features", features]
    # sbt 2's default test task can skip suites when only the external sylc changed.
    return ["sbt", "-batch", "-Dsbt.log.noformat=true", "-Dsbt.supershell=false", "testFull"]


def check_report(language, output, formal):
    """A runner can exit successfully with zero selected tests or skipped integration cases."""
    if language == "python":
        if not re.search(r"^Ran [1-9]\d* tests? in .*?\n\s*OK\s*\Z", output, re.MULTILINE):
            raise RuntimeError("expected a nonempty Python test run without skips")
        for group in ["RealSimTests"] + (["RealFormalTests"] if formal else []):
            if not re.search(rf"\b{group}\b.*\.\.\. ok$", output, re.MULTILINE):
                raise RuntimeError(f"no Python tests passed in {group}")
    elif language == "rust":
        targets = ["rust_live_test"] + (["rust_formal_test"] if formal else [])
        reports = re.split(r"^\s*Running ", output.replace("\\", "/"), flags=re.MULTILINE)
        for name in targets:
            section = next((s for s in reports if s.startswith(f"tests/{name}.rs ")), "")
            if not re.search(r"^test result: ok\. [1-9]\d* passed; 0 failed; 0 ignored;", section, re.MULTILINE):
                raise RuntimeError(f"missing or skipped Rust tests in {name}")
    else:
        result = re.search(r"Passed: Total (\d+), Failed 0, Errors 0, Passed (\d+)", output)
        if not result or not int(result[1]) or result[1] != result[2]:
            raise RuntimeError("expected a nonempty Scala test run without skips")
        # MUnit prints each successful test with a '+' under the suite name.
        for group in ["RealSimTests"] + (["RealFormalTests"] if formal else []):
            if not re.search(rf"^syltest\.{group}:\n[ \t]+\+ ", output, re.MULTILINE):
                raise RuntimeError(f"no Scala tests passed in {group}")


def run(language, sylc, formal):
    env = dict(os.environ, NO_COLOR="1", SYLC=sylc, SYL_REQUIRE_FORMAL=str(int(formal)))
    cwd = ROOT
    if language == "python":
        env["PYTHONPATH"] = str(ROOT / "bindings/python/src")
    if language == "scala":
        cwd = ROOT / "bindings/scala"
    command = suite(language, formal)
    print(f"\n$ {shlex.join(command)}", flush=True)
    result = subprocess.run(command, cwd=cwd, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    check_report(language, result.stdout, formal)


def main(argv):
    args = arguments(argv)
    preflight(args)
    sylc = compiler(args.sylc)
    print(f"Using {sylc} for {'simulation and formal checks' if args.formal else 'simulation'}", flush=True)
    for language in args.languages:
        run(language, sylc, args.formal)
    print("Passed " + ", ".join(args.languages))


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"Verification SDK checks failed: {error}")
