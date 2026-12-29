#!/usr/bin/env python3
"""Measure identical constant workloads on one or two local release compilers."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory

from constants_test import check_signal, tool
from reference_test import Word, decl, identity


def workload(width, count):
    """Each result drives a distinct lane, including the first signed wrap."""
    ty = Word(width, signed=True)
    lines = [identity(ty), f"cell Top() -> q: [{count}] {ty} {{",
             "    " + decl("A", ty, f"-(1 << {width - 1})")]
    expected = []
    for index in range(count):
        operand = index % 128
        lines.extend([f"    const X{index}: {ty} = hold(A - {operand})",
                      f"    q[{index}] := X{index}"])
        expected.append(ty.bits(ty.wrap(ty.minimum - operand)))
    return "\n".join([*lines, "}", ""]), "".join(reversed(expected))


def measure(args, cwd, expected):
    helper = Path(__file__).with_name("word_measure_test.py")
    command = [sys.executable, "-I", "-S", helper, *args]
    env = {k: v for k, v in os.environ.items() if not k.startswith("SYL")}
    result = subprocess.run(command, cwd=cwd, env=env, capture_output=True, encoding="utf-8",
                            timeout=65)
    if result.returncode:
        raise ValueError(result.stderr[:800])
    check_signal(result.stdout, expected, args[0])
    match = re.fullmatch(r"wall_ns=(\d+) peak_rss_bytes=(\d+)", result.stdout.splitlines()[-1])
    if not match:
        raise ValueError("Missing per-process timing or peak RSS")
    return {"wall_ns": int(match[1]), "peak_rss_bytes": int(match[2])}


def binary_digest(path):
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for chunk in iter(lambda: stream.read(64 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def compare(compilers, width, count, repeats, cwd):
    source, expected = workload(width, count)
    (cwd / "cost_test.syl").write_bytes(source.encode())

    def sample(compiler):
        return measure([compiler, "sim", "cost_test.syl", "--top", "Top"], cwd, expected)

    results = []
    for compiler in compilers:
        sample(compiler)
        results.append({"compiler_sha256": binary_digest(compiler), "samples": []})
    for round_number in range(repeats):
        order = range(len(compilers))
        for i in reversed(order) if round_number % 2 else order:
            results[i]["samples"].append(sample(compilers[i]))
    for row in results:
        samples = row["samples"]
        row["median"] = {k: statistics.median(s[k] for s in samples) for k in samples[0]}
    return {"width": width, "calls": count, "source_sha256": hashlib.sha256(source.encode()).hexdigest(),
            "compilers": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", help="Path to a release sylc binary")
    parser.add_argument("candidate", nargs="?", help="Optional second binary, run in alternating order")
    parser.add_argument("--width", type=int, choices=(8, 64, 65, 127, 128, 256), action="append")
    parser.add_argument("--count", type=int, default=512, help="Number of constant calls")
    parser.add_argument("--repeats", type=int, default=7, help="Measured runs after one warm-up")
    args = parser.parse_args()
    if sys.platform not in ("linux", "darwin"):
        parser.error("Per-process RSS measurement requires Linux or macOS wait4")
    if args.count <= 0 or args.repeats <= 0:
        parser.error("Counts must be positive")

    compilers = [tool(path) for path in (args.compiler, args.candidate) if path]
    with TemporaryDirectory(prefix="syl-cost-") as directory:
        for width in args.width or (8, 64):
            print(json.dumps(compare(compilers, width, args.count, args.repeats, Path(directory))),
                  flush=True)


if __name__ == "__main__":
    main()
