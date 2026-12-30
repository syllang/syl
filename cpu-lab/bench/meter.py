#!/usr/bin/env python3
"""Run trusted, local comparison manifests and preserve each trial."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import signal
import subprocess
import threading
import time


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_json(path, value):
    pending = path.with_name(path.name + ".tmp")
    pending.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n")
    pending.replace(path)


def rank(samples, percentile):
    return sorted(samples)[((len(samples) - 1) * percentile + 50) // 100]


def measure(argv, cwd, folder, timeout, env=None):
    """Read the specific child's Linux high-water RSS with wait4."""
    folder.mkdir()
    expired = threading.Event()
    started = time.monotonic_ns()
    with (folder / "stdout").open("wb") as stdout, (folder / "stderr").open("wb") as stderr:
        try:
            child = subprocess.Popen(
                argv, cwd=cwd, stdout=stdout, stderr=stderr, stdin=subprocess.DEVNULL,
                start_new_session=True, env=env,
            )
        except OSError as error:
            return {"error": str(error), "ok": False, "argv": argv}

        def kill_group():
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass

        def expire():
            expired.set()
            kill_group()

        timer = threading.Timer(timeout, expire)
        timer.start()
        try:
            _, status, usage = os.wait4(child.pid, 0)
            elapsed = time.monotonic_ns() - started
            child.returncode = os.waitstatus_to_exitcode(status)
        except KeyboardInterrupt:
            kill_group()
            _, status, _ = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            raise
        finally:
            timer.cancel()
            timer.join()
    return {
        "argv": argv,
        "elapsed_ns": elapsed,
        "peak_rss_kib": usage.ru_maxrss,
        "returncode": child.returncode,
        "timed_out": expired.is_set(),
        "ok": child.returncode == 0 and not expired.is_set(),
        "loadavg": os.getloadavg(),
        "stdout_bytes": (folder / "stdout").stat().st_size,
        "stdout_sha256": digest(folder / "stdout"),
        "stderr_sha256": digest(folder / "stderr"),
    }


def files(root, relative_paths):
    inventory = {}
    for relative in relative_paths:
        source = root / relative
        if not source.resolve().is_relative_to(root):
            raise ValueError(f"input escapes root: {relative}")
        entries = sorted(source.rglob("*")) if source.is_dir() else [source]
        for path in entries:
            if path.is_symlink():
                raise ValueError(f"symlink in input inventory: {path}")
            if path.is_file():
                inventory[str(path.relative_to(root))] = digest(path)
            elif not path.is_dir():
                raise ValueError(f"unavailable input: {path}")
    if not inventory:
        raise ValueError("empty input inventory")
    return inventory


def host():
    cpu_info = Path("/proc/cpuinfo").read_text().splitlines()
    tools = {}
    for key, default in (("SYLC", "sylc"), ("SYLC_C", "sylc-c"), ("ASSEMBLY", "syl-assembly"),
                         ("YOSYS", "yosys"), ("NEXTPNR_ECP5", "nextpnr-ecp5"), ("IVERILOG", "iverilog"), ("VVP", "vvp")):
        local = shutil.which(os.getenv(key, default))
        if local:
            path = Path(local).resolve()
            tools[key] = {"path": str(path), "sha256": digest(path)}
    return {
        "tools": tools,
        "platform": platform.platform(),
        "start_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "start_loadavg": os.getloadavg(),
        "elapsed_boundary": "process launch to wait4 completion, before output validation",
        "python": platform.python_version(),
        "cpu": next(line.partition(":")[2].strip() for line in cpu_info if line.startswith("model name")),
        "affinity": sorted(os.sched_getaffinity(0)),
        "environment": {
            name: os.environ.get(name) for name in (
                "PATH", "LANG", "RUSTUP_TOOLCHAIN", "RAYON_NUM_THREADS",
                "YOSYS_MAX_THREADS", "CARGO_BUILD_JOBS", "SYLC", "SYLC_C", "ASSEMBLY", "YOSYS", "NEXTPNR_ECP5",
            )
        },
    }


def executable(argv, root):
    name = argv[0]
    path = root / name if "/" in name else shutil.which(name)
    if path is None or not Path(path).is_file():
        raise ValueError(f"unavailable executable: {name}")
    resolved = Path(path).resolve()
    return {"path": str(resolved), "sha256": digest(resolved)}


def materialize(source, target, inventory):
    target.mkdir()
    for relative, expected in inventory.items():
        dest = target / relative
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / relative, dest)
        if digest(dest) != expected:
            raise ValueError(f"input changed after registration: {relative}")


def validate_metrics(values, required):
    return all(
        type(values.get(key)) in (int, float)
        and math.isfinite(values[key])
        and (values[key] >= 0 or key == "worst_slack_ns")
        for key in required
    )


def trial(root, folder, workload, variant, inventory):
    folder.mkdir()
    workspace = folder / "inputs"
    materialize(root, workspace, inventory)
    argv = [
        value.replace("{inputs}", str(workspace)).replace("{sample}", folder.name)
        for value in variant["argv"]
    ]
    env = dict(os.environ, **variant.get("env", {}))
    run_folder = folder / "run"
    try:
        checked_executable = executable(variant["argv"], root)
        argv[0] = checked_executable["path"]
        row = measure(argv, workspace, run_folder, workload["timeout_s"], env)
        row["executable"] = checked_executable
    except (OSError, ValueError) as error:
        row = {"error": str(error), "argv": argv, "ok": False}
    if row["ok"]:
        try:
            output = (run_folder / "stdout").read_bytes()
            if any(token.encode() not in output for token in workload.get("stdout_contains", [])):
                raise ValueError("required output token missing")
            checks = workload.get("file_contains", {})
            outputs = sorted(
                set(workload.get("outputs", [])) | set(workload.get("equal_outputs", [])) | set(checks)
            )
            row["outputs"] = files(workspace, outputs) if outputs else {}
            for path, tokens in checks.items():
                if path not in row["outputs"] or any(
                    token.encode() not in (workspace / path).read_bytes() for token in tokens
                ):
                    raise ValueError(f"required token missing from {path}")
            if workload.get("required_metrics"):
                relative = workload.get("metrics_file", "metrics.json")
                metrics_path = workspace / relative
                if not metrics_path.resolve().is_relative_to(workspace):
                    raise ValueError(f"metrics file escapes workspace: {relative}")
                metrics = json.loads(metrics_path.read_bytes())
                if not validate_metrics(metrics, workload["required_metrics"]):
                    raise ValueError("missing or invalid scenario metrics")
                row["metrics"] = metrics
        except (OSError, ValueError, TypeError, AttributeError) as error:
            row.update(ok=False, error=str(error))
    write_json(folder / "trial.json", row)
    return row


def stats(rows, metric_names):
    good = [row for row in rows if row["ok"]]
    result = {"successful": len(good), "failed": len(rows) - len(good)}
    if good:
        durations = [row["elapsed_ns"] for row in good]
        result.update(
            p50_ms=rank(durations, 50) / 1e6,
            p95_ms=rank(durations, 95) / 1e6,
            peak_rss_kib=max(row["peak_rss_kib"] for row in good),
            metrics={
                name: {
                    "p50": rank([row["metrics"][name] for row in good], 50),
                    "p95": rank([row["metrics"][name] for row in good], 95),
                    "min": min(row["metrics"][name] for row in good),
                    "max": max(row["metrics"][name] for row in good),
                }
                for name in metric_names
            },
        )
    return result


def run_case(root, output, workload, manifest_variants, resume=False):
    variants = workload["variants"]
    if not variants or set(variants) - set(manifest_variants):
        raise ValueError("missing or unregistered case variant")
    minimum = 21 if workload["kind"] == "short" else 7
    count = workload.get("count", minimum)
    if type(count) is not int or count < minimum:
        raise ValueError("too few samples for registered workload")
    inventory = files(root, workload["inputs"])
    result_exists = output.exists()
    if result_exists and not resume:
        raise ValueError(f"workload evidence already exists: {output}")
    output.mkdir(exist_ok=resume)
    frozen = output / "inputs.json"
    if frozen.exists():
        if json.loads(frozen.read_bytes()) != inventory:
            raise ValueError(f"input inventory changed since the previous run: {output}")
    else:
        write_json(frozen, inventory)
    names = sorted(variants)
    samples = {name: [] for name in names}
    for index in range(count):
        pivot = index % len(names)
        for name in names[pivot:] + names[:pivot]:
            folder = output / f"{index + 1:03d}-{name}"
            record = folder / "trial.json"
            if resume and folder.exists():
                if record.exists():
                    row = json.loads(record.read_bytes())
                else:
                    row = {"ok": False, "error": "trial interrupted before it published a result"}
                    write_json(record, row)
            else:
                row = trial(root, folder, workload, variants[name], inventory)
            samples[name].append(row)

    summary = {name: stats(rows, workload.get("required_metrics", [])) for name, rows in samples.items()}
    comparable = True
    for path in workload.get("equal_outputs", []):
        hashes = {row["outputs"].get(path) for rows in samples.values() for row in rows if row["ok"]}
        comparable &= len(hashes) == 1 and None not in hashes

    reruns = {}
    reference = workload.get("reference")
    if reference:
        baseline = summary[reference]
        for name, result in summary.items():
            if name == reference or result["failed"] or baseline["failed"]:
                continue
            deltas = {}
            if workload.get("compare_process_totals", True):
                deltas.update(
                    (key, (result[key] / baseline[key] - 1) * 100)
                    for key in ("p50_ms", "peak_rss_kib") if baseline[key] > 0
                )
            for stat, keys in (
                ("p50", workload.get("regression_p50_metrics", [])),
                ("max", workload.get("regression_max_metrics", [])),
            ):
                for key in keys:
                    basis = baseline["metrics"][key][stat]
                    if basis > 0:
                        deltas[key] = (result["metrics"][key][stat] / basis - 1) * 100
            if any(delta > 15 for delta in deltas.values()):
                reruns[name] = deltas

    exceeded = {}
    for name, result in summary.items():
        exceeded[name] = [
            key for key, cap in workload.get("caps", {}).items() if result.get(key, math.inf) > cap
        ]
        for key, cap in workload.get("metrics_p95_caps", {}).items():
            if result.get("metrics", {}).get(key, {}).get("p95", math.inf) > cap:
                exceeded[name].append(key)
    return {
        "statistics": summary,
        "compare_process_totals": workload.get("compare_process_totals", True),
        "equal_outputs": comparable,
        "over_budget": exceeded,
        "rerun_required": reruns,
        "ok": comparable and not any(exceeded.values()) and not reruns
        and not any(result["failed"] for result in summary.values()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    root = args.root.resolve()
    manifest = json.loads(args.manifest.read_bytes())
    if manifest["version"] != 1:
        parser.error("unsupported measurement manifest version")
    names = list(manifest["workloads"]) + list(manifest["variants"])
    if any(not name or not all(c.isascii() and (c.isalnum() or c in "_-") for c in name) for name in names):
        parser.error("case and variant names must be ASCII letters, digits, underscores or hyphens")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=args.resume)
    host_now = host()
    if args.resume:
        if json.loads((output / "manifest.json").read_bytes()) != manifest:
            parser.error("cannot resume with a different measurement manifest")
        prior = json.loads((output / "host.json").read_bytes())
        identity = ("platform", "cpu", "python", "affinity", "environment", "tools")
        if any(prior.get(key) != host_now[key] for key in identity):
            parser.error("cannot resume with a different host or tool environment")
        number = len(list(output.glob("resume-*.json"))) + 1
        write_json(output / f"resume-{number:03d}.json", host_now)
    else:
        write_json(output / "manifest.json", manifest)
        write_json(output / "host.json", host_now)
    results = {}
    for name, workload in manifest["workloads"].items():
        results[name] = run_case(root, output / name, workload, manifest["variants"], args.resume)
        write_json(output / "summary.json", results)
    return 0 if results and all(row["ok"] for row in results.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
