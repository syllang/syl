#!/usr/bin/env python3
"""Check the positive word corpus on a batch backend or Verilator.

Exit 1 on a discrepancy, or 3 when a requested CUDA capability is unavailable.
"""

from __future__ import annotations

import argparse
import collections
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

from constants_test import ToolExit, check_diagnostics, run, tool
from wide_cases_test import wide_cases

BACKENDS = ("cpu-ref", "cpu-simd", "cpu-jit", "gpu-cuda", "verilator")


def chunks(case):
    """With one lane and one output word the batch digest is that exact word."""
    if len(case.expected) <= 64:
        yield "Top", case.source, int(case.expected, 2)
        return
    value = int(case.expected, 2)
    for offset in range(0, len(case.expected), 64):
        # Select a single contiguous chunk per run. An aggregate checksum
        # would be unable to distinguish all possible wide bit patterns.
        width = min(64, len(case.expected) - offset)
        wrapper = f"""cell Chunk() -> word: UInt<{width}> {{
    let v = place Top()
    word := v[{offset + width - 1}:{offset}]
}}
"""
        yield "Chunk", case.source + wrapper, (value >> offset) & ((1 << 64) - 1)


def check_batch(text, backend, top, expected):
    name = "gpu-cuda/batch" if backend == "gpu-cuda" else backend
    header = f"{top} backend={name} batch=1 cycles=1 seed=0 digest="
    match = re.fullmatch(re.escape(header) + r"(\d+)(?: cache=(?:hit|miss))?\n?", text)
    if not match or int(match[1]) != expected:
        raise ValueError(f"Expected {header}{expected}, got {text[:240]}")


def batch_case(case, cwd, compiler, backend):
    options = ["--backend", backend, "--batch", "1", "--threads", "1"]
    if backend == "gpu-cuda":
        options.extend(["--gpu-mode", "batch", "--gpu-cache-dir", str(cwd.parent / "cuda")])
    for top, source, expected in chunks(case):
        (cwd / "case_test.syl").write_text(source, encoding="utf-8")
        result = run(cwd, compiler, "--diagnostics-format", "json", "sim", "case_test.syl",
                     "--top", top, *options, timeout=90)
        check_diagnostics(result.stderr, None)
        check_batch(result.stdout, backend, top, expected)


def check_verilator(cases, output):
    signals = [line for line in output.splitlines() if line.startswith("q_")]
    for index, case in enumerate(cases):
        expected = f"q_{case.id}={case.expected}"
        actual = signals[index] if index < len(signals) else None
        if actual != expected:
            raise ValueError(f"{case.key} expected {expected}, got {actual}")
    if len(signals) != len(cases):
        raise ValueError("Unexpected extra outputs from Verilator")


def verilate(cases, cwd, compiler):
    # Compile the emitted modules in one invocation. Only rename each module
    # declaration so the complete set can coexist in a single testbench.
    designs, wires, reads = [], [], []
    for case in cases:
        (cwd / "case_test.syl").write_text(case.source, encoding="utf-8")
        result = run(cwd, compiler, "--diagnostics-format", "json", "emit", "case_test.syl",
                     "--top", "Top")
        check_diagnostics(result.stderr, None)
        name = f"Top_{case.id}"
        source, count = re.subn(r"\bmodule\s+Top\b", f"module {name}", result.stdout)
        if count != 1:
            raise ValueError(f"{case.key} expected one Top declaration")
        designs.append(source)
        wires.append(f"wire [{len(case.expected) - 1}:0] q_{case.id};")
        wires.append(f"{name} dut_{case.id} (.q(q_{case.id}));")
        reads.append(f'$display("q_{case.id}=%b", q_{case.id});')
    bench = [*designs, "module tb;", *wires, "initial begin", "#1;", *reads,
             "$finish;", "end", "endmodule", ""]
    (cwd / "bench_test.sv").write_text("\n".join(bench), encoding="utf-8")
    run(cwd, tool("verilator"), "--binary", "--timing", "--top-module", "tb",
        "-j", "2", "bench_test.sv", timeout=180)
    check_verilator(cases, run(cwd, "./obj_dir/Vtb").stdout)


def unsupported(exc, backend):
    if backend != "gpu-cuda" or not isinstance(exc, ToolExit) or exc.result.returncode != 1:
        return False
    try:
        report = json.loads(exc.result.stderr)
        entry, = report["diagnostics"]
        if (report["schema_version"], entry["code"], entry["severity"]) != (1, "E_SIM", "error"):
            return False
        reason = entry["message"]
    except (ValueError, TypeError, KeyError):
        return False
    return isinstance(reason, str) and (reason in (
        "nvcc is unavailable",
        "nvcc is installed but no usable CUDA device is available",
        "expression exceeds 128 bits",
    ) or re.fullmatch(r"wide unsliced expression on SignalId\(\d+\)", reason) is not None)


def compare(cases, compiler, backend, jobs, cwd):
    def trial(case):
        try:
            if backend == "verilator":
                verilate(cases, cwd, compiler)
            else:
                directory = cwd / case.id
                directory.mkdir()
                batch_case(case, directory, compiler, backend)
            return "pass"
        except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as exc:
            status = "unsupported" if unsupported(exc, backend) else "failure"
            print(json.dumps({"backend": backend, "case": case.key if case else "verilator",
                              "status": status, "error": str(exc)}), file=sys.stderr)
            return status

    if backend == "verilator":
        return collections.Counter({trial(None): len(cases)})
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        return collections.Counter(pool.map(trial, cases))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sylc", default=os.environ.get("SYLC", "sylc"))
    parser.add_argument("--backend", choices=BACKENDS, required=True)
    parser.add_argument("--jobs", type=int, choices=range(1, 9), default=2)
    parser.add_argument("--case", help="Only run this source id, case key or group")
    args = parser.parse_args()
    rows = [c for c in wide_cases() if not c.code]
    if args.case is not None:
        rows = [c for c in rows if args.case in (c.id, c.key, c.group)]
    if not rows:
        parser.error("No matching positive cases")
    try:
        compiler = tool(args.sylc)
    except ValueError as exc:
        parser.error(str(exc))
    with TemporaryDirectory(prefix="syl-backends-") as directory:
        counts = compare(rows, compiler, args.backend, args.jobs, Path(directory))
    print(json.dumps({"backend": args.backend, "checked": len(rows),
                      **{status: counts[status] for status in ("pass", "unsupported", "failure")}}))
    if counts["failure"]:
        return 1
    return 3 if counts["unsupported"] else 0


if __name__ == "__main__":
    sys.exit(main())
