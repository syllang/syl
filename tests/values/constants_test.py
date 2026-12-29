#!/usr/bin/env python3
"""Replay scalar constants, or use --case NAME --dump to recover a minimal source and result."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from scalar_cases_test import scalar_cases
from wide_cases_test import wide_cases

BENCH = """module tb;
  Top dut();
  initial begin
    #1;
    $display("q=%b", dut.q);
    $finish;
  end
endmodule
"""


def tool(name):
    path = shutil.which(name)
    if not path:
        raise ValueError(f"Required executable {name!r} was not found")
    return str(Path(path).absolute())


class ToolExit(ValueError):
    def __init__(self, result, expected):
        self.result = result
        super().__init__(f"{result.args} exited {result.returncode}, expected {expected}. "
                         f"{result.stderr[:800] or result.stdout[:800]}")


def run(cwd, *command, status=0, timeout=30):
    env = {key: value for key, value in os.environ.items() if not key.startswith("SYL")}
    result = subprocess.run(command, cwd=cwd, env=env, timeout=timeout, capture_output=True,
                            encoding="utf-8", check=False)
    if result.returncode != status:
        raise ToolExit(result, status)
    return result


def check_signal(output, expected, backend):
    signals = [s[2:] for s in output.splitlines() if s.startswith("q=")]
    if signals != [expected]:
        raise ValueError(f"{backend} expected q={expected}, got {signals}")


def check_diagnostics(text, code):
    messages = json.loads(text)
    observed = [(entry["severity"], entry["code"]) for entry in messages["diagnostics"]]
    expected = [("error", code)] if code else []
    if messages["schema_version"] != 1 or observed != expected:
        raise ValueError(f"Expected diagnostics v1 {expected}, got {text[:800]}")


def check_case(case, cwd, compiler, rtl):
    (cwd / "case_test.syl").write_text(case.source, encoding="utf-8")
    for args in [("check", "case_test.syl"), ("emit", "case_test.syl", "--top", "Top")]:
        result = run(cwd, compiler, "--diagnostics-format", "json", *args,
                     status=1 if case.code else 0)
        check_diagnostics(result.stderr, case.code)
    if case.code:
        if result.stdout:
            raise ValueError("Invalid program emitted RTL")
        return "resource_limit" if case.group == "resource_limit" else "reject"
    if not result.stdout.strip():
        raise ValueError("No RTL emitted")
    native = run(cwd, compiler, "sim", "case_test.syl", "--top", "Top")
    check_signal(native.stdout, case.expected, "native")
    if rtl:
        iverilog, vvp = rtl
        (cwd / "design_test.sv").write_text(result.stdout, encoding="utf-8")
        (cwd / "bench_test.sv").write_text(BENCH, encoding="utf-8")
        run(cwd, iverilog, "-g2012", "-s", "tb", "-o", "tb.vvp", "design_test.sv", "bench_test.sv")
        check_signal(run(cwd, vvp, "tb.vvp").stdout, case.expected, "Icarus")
    return "pass"


def replay(cases, compiler, rtl, jobs):
    def test(case):
        try:
            with TemporaryDirectory(prefix="syl-values-") as directory:
                return check_case(case, Path(directory), compiler, rtl)
        except (ValueError, OSError, KeyError, TypeError, subprocess.SubprocessError) as exc:
            print(json.dumps({"id": case.id, "case": case.key, "error": str(exc)}), file=sys.stderr)
            return "failure"

    with ThreadPoolExecutor(max_workers=jobs) as pool:
        reports = list(pool.map(test, cases))
    counts = {key: reports.count(key) for key in ("pass", "reject", "failure")}
    if "resource_limit" in reports:
        counts["resource_limit"] = reports.count("resource_limit")
    print(json.dumps({"checked": len(cases), "icarus": bool(rtl), **counts}))
    return int(counts["failure"] > 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sylc", default=os.environ.get("SYLC", "sylc"), help="Compiler path or name")
    parser.add_argument("--rtl", action="store_true", help="Also compare every output with Icarus")
    parser.add_argument("--wide", action="store_true", help="Use the word-width and resource corpus")
    parser.add_argument("--case", help="Only run this source id, case key or group")
    parser.add_argument("--dump", action="store_true", help="Print canonical JSONL without running tools")
    parser.add_argument("--jobs", type=int, choices=range(1, 9), default=2)
    args = parser.parse_args()
    cases = wide_cases() if args.wide else scalar_cases()
    if args.case is not None:
        cases = [row for row in cases if args.case in (row.id, row.key, row.group)]
        if not cases:
            parser.error(f"Unknown case or group {args.case!r}")
    if args.dump:
        for case in cases:
            sys.stdout.buffer.write(case.json_line().encode())
        return 0

    try:
        compiler = tool(args.sylc)
        rtl = (tool("iverilog"), tool("vvp")) if args.rtl else None
    except ValueError as exc:
        parser.error(str(exc))
    return replay(cases, compiler, rtl, args.jobs)


if __name__ == "__main__":
    sys.exit(main())
