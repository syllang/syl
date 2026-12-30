#!/usr/bin/env python3
"""Compare two trusted local Syl revisions with the same release benchmarks.

Requires Linux /proc, Python with tarfile's data filter, Git and a Rust toolchain.
Pin RUSTUP_TOOLCHAIN and use --offline with a prepared Cargo cache. Both revisions
must support the current checkout's benchmark API. Each commit builds in a separate
subdirectory of CARGO_TARGET_DIR/compare_performance (default target/compare_performance).
Only the final JSON report goes to stdout.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tarfile
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SIDES = ("baseline", "candidate")
HARNESS = (
    "crates/syl_session/src/cutover_tests/perf_support_test.rs",
    "crates/syl_session/src/cutover_tests/perf_tests.rs",
    "crates/syl_session/src/cutover_tests/scale_fixture_tests.rs",
    "crates/sylc/tests/query_perf_test.rs",
)
TESTS = {
    "syl_session": (
        "cutover_tests::perf_tests::query_cutover_measurements",
        "cutover_tests::perf_tests::scale_workspace_measurements",
    ),
    "query_perf_test": ("cold_mvp_emit_measurements", "scale_emit_measurements"),
}
METRICS = {
    "SESSION": ("cold_pair", "repeat_ide", "body_edit", "signature_edit", "cold_mvp_hwir"),
    "EMIT": ("cold_mvp_emit", "repeat_query"),
    "SCALE": ("cold_load_hwir", "leaf_body_edit_ide", "leaf_body_edit_hwir", "sig_edit_hwir"),
    "SCALE_EMIT": ("cold_load_emit",),
}
CLI = {
    "check_mvp": ["check", "examples/mvp"],
    "emit_mvp": ["emit", "examples/mvp"],
    "check_counter": ["check", "examples/mvp/counter.syl"],
    "check_comb_alu": ["check", "examples/mvp/comb_alu.syl"],
    "emit_skid": ["emit", "examples/std/skid.syl"],
    "sim_skid": [
        "sim", "examples/std/skid.syl", "--top", "SkidBuffer",
        "--param", "T_WIDTH=8", "--cycles", "2",
    ],
}
STD_FLAGS = ["--std-root", "examples/std"]


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def run(argv, cwd, env=None):
    return subprocess.run(argv, cwd=cwd, env=env, capture_output=True, check=True)


def git(*args) -> bytes:
    return run(["git", *args], ROOT, dict(os.environ, GIT_NO_LAZY_FETCH="1")).stdout


def export(revision, dest, harness):
    commit = git("rev-parse", "--verify", "--end-of-options", revision + "^{commit}").decode().strip()
    archive = git("archive", "--format=tar", commit)
    with tarfile.open(fileobj=io.BytesIO(archive)) as files:
        files.extractall(dest, filter="data")
    for name, source in harness.items():
        (dest / name).write_bytes(source)
    return {"commit": commit, "lock_sha256": sha((dest / "Cargo.lock").read_bytes())}


def copy_inputs(source, dest, *, extra=()):
    """Isolate external inputs from each build's embedded standard library."""
    inventory = {}
    roots = [(source / "examples" / kind, Path("examples") / kind) for kind in ("mvp", "std")]
    for folder, prefix in (*roots, *extra):
        if prefix.is_absolute() or ".." in prefix.parts:
            raise ValueError(f"invalid input prefix: {prefix}")
        files = sorted(folder.rglob("*.syl"))
        if not files:
            raise ValueError(f"no Syl inputs in {folder}")
        for path in files:
            relative = prefix / path.relative_to(folder)
            target = dest / relative
            if str(relative) in inventory:
                if sha(path.read_bytes()) != inventory[str(relative)]:
                    raise ValueError(f"conflicting Syl inputs for {relative}")
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
            inventory[str(relative)] = sha(target.read_bytes())
    return inventory


def differences(left, right):
    return sorted(key for key in left.keys() | right.keys() if left.get(key) != right.get(key))


def toolchain(source):
    rustc = os.environ.get("RUSTC", "rustc")
    return {
        "rustc": run([rustc, "-vV"], source).stdout.decode().strip(),
        "cargo": run(["cargo", "-V"], source).stdout.decode().strip(),
    }


def artifacts(output):
    for line in output.splitlines():
        record = json.loads(line)
        if record.get("reason") != "compiler-artifact" or not record.get("executable"):
            continue
        name, profile = record["target"]["name"], record["profile"]
        if name not in (*TESTS, "sylc") or profile["test"] != (name in TESTS):
            continue
        if profile["debug_assertions"] or profile["opt_level"] == "0":
            raise ValueError(f"{name} requires an optimized release build")
        yield name, Path(record["executable"]), profile


def build(source, target, offline):
    flags = ["--locked", "--release", "--no-run", "--message-format=json-render-diagnostics"]
    if offline:
        flags.append("--offline")
    binaries, identities = {}, {}
    private = source.parent / "binaries" / source.name
    private.mkdir(parents=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    for args in (["-p", "syl_session", "--lib"], ["-p", "sylc", "--test", "query_perf_test"]):
        result = run(["cargo", "test", *flags, *args], source, env)
        for name, path, profile in artifacts(result.stdout):
            # The next build may reuse the same target if both SHAs are equal.
            executable = private / name
            shutil.copy2(path, executable)
            binaries[name] = executable
            identities[name] = {"profile": profile, "sha256": sha(executable.read_bytes())}
    missing = {*TESTS, "sylc"} - binaries.keys()
    if missing:
        raise ValueError(f"missing Cargo artifacts {sorted(missing)}")
    return binaries, identities


def rank(samples, percent):
    return sorted(samples)[((len(samples) - 1) * percent + 50) // 100]


def parse_tests(output, mvp_only=False):
    expected = {"SESSION", "EMIT"}
    if not mvp_only:
        expected.update(f"{kind}_{size}" for kind in ("SCALE", "SCALE_EMIT") for size in (50, 100))
    parsed = {}
    for kind, payload in re.findall(r"SYL_PERF_([A-Z_]+) (\{.*\})", output):
        row = json.loads(payload)
        key = kind + ("_" + str(row["file_count"]) if "file_count" in row else "")
        if key not in expected or key in parsed or row.get("profile") != "release":
            raise ValueError(f"unexpected, duplicate or non-release record {key}")
        for metric in METRICS[kind]:
            stats = row.get(metric + "_us", {})
            values = stats.get("samples_ns", [])
            n = 21 if metric in ("repeat_query", "repeat_ide") else 7
            if (
                stats.get("n") != n or len(values) != n
                or any(type(value) is not int or value < 0 for value in values)
                or any(stats.get(f"p{p}") != rank(values, p) // 1000 for p in (50, 95))
            ):
                raise ValueError(f"inconsistent samples for {key}.{metric}")
        parsed[key] = row
    if parsed.keys() != expected:
        raise ValueError(f"missing benchmark records {sorted(expected - parsed.keys())}")
    return parsed


def environment(workspace):
    return dict(
        os.environ, SYL_PERF_RAW="1", SYL_PERF_WORKSPACE=str(workspace),
        SYL_STD_ROOT=str(workspace / "examples/std"),
    )


def rust_round(binaries, workspace, mvp_only):
    output = []
    for name, tests in TESTS.items():
        selected = tests[:1] if mvp_only else tests
        cmd = [binaries[name], "--ignored", "--exact", "--nocapture", "--test-threads=1", *selected]
        output.append(run(cmd, workspace, environment(workspace)).stdout.decode())
    return parse_tests("\n".join(output), mvp_only)


def order(index):
    return SIDES if index % 2 == 0 else SIDES[::-1]


def cli_samples(binaries, workspaces, args, count, warmups):
    samples = {side: {"samples_ns": []} for side in SIDES}
    for index in range(warmups + count):
        for side in order(index):
            cmd = [binaries[side]["sylc"], *args, *STD_FLAGS]
            cwd = workspaces[side]
            env = environment(cwd)
            started = time.perf_counter_ns()
            result = run(cmd, cwd, env)
            elapsed = time.perf_counter_ns() - started
            if args[0] == "emit" and b"module " not in result.stdout:
                raise ValueError(f"missing RTL output from {side} {args}")
            if args[0] == "sim" and b"SkidBuffer cycles=2" not in result.stdout:
                raise ValueError(f"missing simulation output from {side} {args}")
            identity = {
                "stdout_bytes": len(result.stdout), "stdout_sha256": sha(result.stdout),
                "stderr_bytes": len(result.stderr), "stderr_sha256": sha(result.stderr),
            }
            row = samples[side]
            if row.setdefault("output", identity) != identity:
                raise ValueError(f"unstable output from {side} {args}")
            if index >= warmups:
                row["samples_ns"].append(elapsed)
    return {"argv": [*args, *STD_FLAGS], **samples}


def measure(binaries, workspaces, args, mvp_only=False):
    rounds = []
    for index in range(args.rounds):
        row = {"order": order(index), "loadavg": os.getloadavg()}
        for side in row["order"]:
            row[side] = rust_round(binaries[side], workspaces[side], mvp_only)
        rounds.append(row)
    cli = {
        name: cli_samples(binaries, workspaces, argv, args.cli_samples, args.warmups)
        for name, argv in CLI.items() if not mvp_only or name.endswith("_mvp")
    }
    return {"rust": rounds, "cli": cli}


def percentiles(rounds):
    medians = [rank(values, 50) for values in rounds]
    tails = [rank(values, 95) for values in rounds]
    return {
        "rounds": len(rounds), "samples_per_round": len(rounds[0]),
        "p50_us": statistics.median(medians) / 1000,
        "p95_us": statistics.median(tails) / 1000,
        "p50_range_us": [min(medians) / 1000, max(medians) / 1000],
    }


def comparison(samples, matched):
    row = {side: percentiles(samples[side]) for side in SIDES}
    base, candidate = (row[side]["p50_us"] for side in SIDES)
    row["p50_delta_pct"] = round((candidate / base - 1) * 100, 2) if matched and base else None
    return row


def summarize(samples, matched):
    summary = {}
    rounds = samples["rust"]
    for group, record in rounds[0]["baseline"].items():
        for key in record:
            if not key.endswith("_us") or (not matched and not key.startswith("cold_mvp_")):
                continue
            values = {
                side: [row[side][group][key]["samples_ns"] for row in rounds] for side in SIDES
            }
            summary[f"{group.lower()}.{key[:-3]}"] = comparison(values, matched)
    for key, record in samples["cli"].items():
        values = {side: [record[side]["samples_ns"]] for side in SIDES}
        result = comparison(values, matched)
        result["same_output"] = record["baseline"]["output"] == record["candidate"]["output"]
        summary[f"cli.{key}"] = result
    return summary


def compare(args, temp):
    if any((directory / "syl.toml").exists() for directory in temp.parents):
        raise ValueError("set TMPDIR outside a Syl project to avoid implicit manifest discovery")
    targets = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target").resolve()
    script_sha256 = sha(Path(__file__).read_bytes())
    harness = {name: (ROOT / name).read_bytes() for name in HARNESS}
    revisions, inputs, workspaces, sources = {}, {}, {}, {}
    for side in SIDES:
        sources[side] = temp / side
        revisions[side] = export(getattr(args, side), sources[side], harness)
        workspaces[side] = temp / "inputs" / side
        inputs[side] = copy_inputs(sources[side], workspaces[side])
    compiler = toolchain(sources["baseline"])
    if compiler != toolchain(sources["candidate"]):
        raise ValueError("toolchains differ, pin RUSTUP_TOOLCHAIN for both builds")
    binaries = {}
    for side in SIDES:
        print(f"Building {side} {revisions[side]['commit']}", file=sys.stderr)
        # Archive files preserve the commit time. A shared target for distinct
        # commits can incorrectly look fresh when the next revision is older.
        target = targets / "compare_performance" / revisions[side]["commit"]
        binaries[side], revisions[side]["artifacts"] = build(sources[side], target, args.offline)
        version = run([binaries[side]["sylc"], "--version"], workspaces[side])
        revisions[side]["sylc"] = version.stdout.decode().strip()
    for name in (*TESTS, "sylc"):
        profiles = [revisions[side]["artifacts"][name]["profile"] for side in SIDES]
        if profiles[0] != profiles[1]:
            raise ValueError(f"release profiles differ for {name}")
    inputs["changed"] = differences(inputs["baseline"], inputs["candidate"])
    inputs["harness_sha256"] = {name: sha(data) for name, data in harness.items()}
    inputs["script_sha256"] = script_sha256
    print("Measuring both revisions on baseline inputs", file=sys.stderr)
    samples = {"matched": measure(binaries, dict.fromkeys(SIDES, workspaces["baseline"]), args)}
    if inputs["changed"]:
        print("Measuring MVP on each revision's own inputs", file=sys.stderr)
        samples["checkout"] = measure(binaries, workspaces, args, mvp_only=True)
    cpu = Path("/proc/cpuinfo").read_text()
    model = re.search(r"^model name\s*:\s*(.+)$", cpu, re.MULTILINE)
    return {
        "schema_version": 1,
        "revisions": revisions, "inputs": inputs,
        "toolchain": {**compiler, "python": platform.python_version()},
        "host": {
            "kernel": platform.release(), "arch": platform.machine(),
            "cpu": model.group(1) if model else platform.processor(),
            "affinity": sorted(os.sched_getaffinity(0)),
            "environment": {
                key: os.environ[key] for key in (
                    "RUSTUP_TOOLCHAIN", "CARGO_BUILD_JOBS", "CARGO_INCREMENTAL",
                    "CARGO_BUILD_TARGET", "RAYON_NUM_THREADS",
                ) if key in os.environ
            },
        },
        "method": {
            "cargo": "test --locked --release --no-run",
            "offline": args.offline or os.environ.get("CARGO_NET_OFFLINE") == "true",
            "rust_rounds": args.rounds, "cli_samples": args.cli_samples,
            "cli_discarded_pairs": args.warmups,
            "order": "Alternate baseline-first and candidate-first, including CLI warmups.",
            "statistics": (
                "Use raw nanoseconds and nearest index round((n-1)*p) with ties up. "
                "Take medians of per-round p50 and p95. Rust compact counters use whole us. "
                "Delta is 100*(candidate/baseline-1) on matched p50 only."
            ),
            "scope": (
                "Matched uses baseline MVP and std for both programs. Checkout repeats MVP "
                "on each revision's own corpus only when inputs differ. Synthetic generators "
                "and the corrected two-file width fixture come from the shared harness."
            ),
            "limits": [
                "Cold Rust creates a fresh host. Editor timings use in-process queries.",
                "CLI includes fresh process, captured output and exit. Filesystem caches stay warm.",
                "Linux VmRSS and VmHWM are process-wide KiB counters. Other workloads may interfere.",
                "Seven-sample p95 is the maximum. Timings are observations without pass thresholds.",
            ],
        },
        "summary": {name: summarize(values, name == "matched") for name, values in samples.items()},
        "samples": samples,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", help="local Git revision supplying matched inputs")
    parser.add_argument("candidate", nargs="?", default="HEAD", help="local Git revision (default HEAD)")
    parser.add_argument("--rounds", type=int, default=4, help="Rust rounds per side (default 4)")
    parser.add_argument(
        "--cli-samples", type=int, default=25, help="processes per case and side (default 25)",
    )
    parser.add_argument(
        "--warmups", type=int, default=2, help="discarded CLI pairs per case (default 2)",
    )
    parser.add_argument("--offline", action="store_true", help="build with Cargo --offline")
    args = parser.parse_args(argv)
    if min(args.rounds, args.cli_samples) < 1 or args.warmups < 0:
        parser.error("rounds and CLI samples must be positive and warmups nonnegative")
    if not Path("/proc/self/status").is_file() or not hasattr(tarfile, "data_filter"):
        parser.error("Linux /proc and Python with tarfile.data_filter are required")
    try:
        with tempfile.TemporaryDirectory(prefix="syl-perf-") as temp:
            result = compare(args, Path(temp))
    except subprocess.CalledProcessError as exc:
        detail = (exc.stderr or exc.stdout).decode(errors="replace")
        parser.exit(1, f"{exc}\n{detail}\n")
    except (OSError, ValueError, tarfile.TarError) as exc:
        parser.exit(1, f"{exc}\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
