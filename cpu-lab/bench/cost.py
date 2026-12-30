#!/usr/bin/env python3
"""Measure one real W2 public matrix case and verify its behavior before mapping."""

import argparse
import json
import os
from pathlib import Path
from resource import RUSAGE_CHILDREN, getrusage
import shutil
import subprocess
import sys
from time import monotonic_ns

from meter import digest, write_json
from physical import route_rtl
from xc7 import map_rtl


def read_filelist(folder):
    inputs = []
    for name in (folder / "filelist.f").read_text().splitlines():
        if not name.strip():
            continue
        path = folder / name.strip()
        if not path.resolve().is_relative_to(folder):
            raise ValueError(f"RTL list entry outside build directory: {name}")
        inputs.append(path.read_bytes())
    if not inputs:
        raise ValueError("compiler emitted an empty RTL file list")
    return b"\n".join(inputs)



def comparable_trace(rows):
    # The public matrix audit uses these same transfer validity guards. Preserve
    # every raw sample in native.jsonl/rtl/sv.jsonl for debugging.
    validity = {
        "mul_tag": "mul_done",
        "req_id": "req_valid",
        "req_data": "req_valid",
        "req_addr": "req_valid",
        "req_write": "req_valid",
    }
    normalized = []
    for row in rows:
        result = {**row}
        for phase in ("pre", "post"):
            sample = row[phase]
            result[phase] = {
                signal: value for signal, value in sample.items()
                if sample.get(validity.get(signal)) != 0
            }
        if row["cycle"] == 0:
            result["pre"] = {}
        normalized.append(result)
    return normalized

def authored_paths(lab, out, candidate, stem):
    if candidate == "A":
        return [lab / "manual/bindings" / (("d" if stem == "dma" else stem) + ".syl")]
    if candidate == "C":
        return [lab / "profiles/c/bindings" / (("d" if stem == "dma" else stem) + ".syl")]
    profile = out / f"profiles/{stem}.profile"
    packages = {
        profile.with_name(line.split()[1] + ".pkg")
        for line in profile.read_text().splitlines() if line.startswith("use ")
    }
    return sorted({profile, *packages})


def evaluate(lab, out, candidate, host, variant, route=False):
    # These adapters are the same independent observations used by the W2 correctness matrix.
    sys.path[:0] = [str(lab / "tools/matrix"), str(lab), str(lab / "tests")]
    from assemble import HOSTS, bindings, prepare, variants
    from copy_bus import copy_driver, validate_dma
    from processor import cpu_driver, reference, validate_cpu
    from sim import native, replay_sv

    config = variants(host)[variant]
    seed = 2026
    out.mkdir()
    initial_rss = getrusage(RUSAGE_CHILDREN).ru_maxrss
    t = monotonic_ns()
    compiler, argv, top = prepare(lab, out, candidate, host, config)
    compile_ms = (monotonic_ns() - t) / 1e6
    compile_rss = getrusage(RUSAGE_CHILDREN).ru_maxrss
    if initial_rss:
        raise ValueError("compile peak requires a fresh cost worker")
    plan = bindings(out, candidate, compiler, argv)
    rtl = read_filelist(out / "rtl")
    rtl_path = out / "design.sv"
    rtl_path.write_bytes(rtl)

    driver = copy_driver(config["N"], seed) if host == "D" else cpu_driver(host)
    t = monotonic_ns()
    ports, trace = native(out, compiler, argv, driver)
    native_duration = (monotonic_ns() - t) / 1e9
    t = monotonic_ns()
    actual = replay_sv(out / "rtl", top, ports, trace)
    rtl_duration = (monotonic_ns() - t) / 1e9

    retirements = 0
    if host == "D":
        expected_metrics = validate_dma(trace, config, seed)
        observed_metrics = validate_dma(actual, config, seed)
        event_bytes = (out / "rtl/sv.jsonl").stat().st_size
    else:
        _, frames = reference(out, host, actual, config, seed, compiler)
        expected_metrics = validate_cpu(host, trace, config)
        observed_metrics = validate_cpu(host, actual, config)
        retirements = sum(len(row["arch"]) for row in frames)
        event_bytes = (out / "actual.jsonl").stat().st_size
    if observed_metrics != expected_metrics:
        raise ValueError("native and emitted RTL evidence diverged")

    # Native/RTL equality was already checked on the entire active trace.
    write_json(out / "comparison.json", {
        "observations": comparable_trace(actual),
        "architecture": observed_metrics,
    })
    t = monotonic_ns()
    mapped = map_rtl(rtl_path, top, out / "xc7", os.environ.get("YOSYS", "yosys"))
    synth_ms = (monotonic_ns() - t) / 1e6
    authored = authored_paths(lab, out, candidate, HOSTS[host][2])
    authored_root = out if candidate == "B" else lab
    lines = {str(path.relative_to(authored_root)): len(path.read_text().splitlines()) for path in authored}
    assembly_commands = [
        row for line in (out / "commands.jsonl").read_text().splitlines()
        if (row := json.loads(line))[1] == "generate"
    ]
    metrics = {
        **mapped,
        "compile_ms": compile_ms,
        "compile_peak_rss_kib": compile_rss,
        "synth_ms": synth_ms,
        "native_cycles_sec": len(trace) / native_duration,
        "rtl_cycles_sec_including_build": len(actual) / rtl_duration,
        "retired_sec": retirements / native_duration,
        "event_bytes": event_bytes,
        "authored_lines": sum(lines.values()),
        "authored_files": len(lines),
        "assembly_commands": len(assembly_commands),
    }
    if route:
        transfers = len(observed_metrics["requests"]) if host == "D" else retirements
        metrics.update(route_rtl(
            rtl_path, top, out / "ecp5",
            os.environ.get("YOSYS", "yosys"), os.environ.get("NEXTPNR_ECP5", "nextpnr-ecp5"),
            transfers / len(actual),
        ))
    write_json(out / "metrics.json", metrics)
    compiler_path = Path(shutil.which(compiler) or compiler).resolve(strict=True)
    compiler_version = subprocess.run(
        [compiler_path, "--version"], capture_output=True, text=True, check=True
    ).stdout.strip()
    write_json(out / "workload.json", {
        "candidate": candidate, "host": host, "variant": variant, "seed": seed,
        "config": config, "compiler": str(compiler_path), "compiler_version": compiler_version,
        "compiler_sha256": digest(compiler_path),
        "authored_sources": lines, "assembly_commands": assembly_commands,
        "binding_hash": plan, "retirements": retirements,
        "cycles": len(trace), "native_seconds": native_duration,
        "rtl_seconds_including_build": rtl_duration,
    })



def discard_rebuildable(directory):
    artifacts = {
        str(path.relative_to(directory)): digest(path)
        for path in (
            directory / "rtl/bench", directory / "xc7/dut.sv",
            directory / "ecp5/placed.json", directory / "ecp5/synthesis.json",
            directory / "ecp5/dut.sv",
        ) if path.is_file()
    }
    write_json(directory / "rebuildable_digests.json", artifacts)
    for relative in artifacts:
        (directory / relative).unlink()

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--candidate", required=True, choices=("A", "B", "C"))
    parser.add_argument("--host", required=True, choices=("V0", "P0", "D"))
    parser.add_argument("--profile", required=True, choices=("base", "slow", "sync", "single", "fixed"))
    parser.add_argument("--route", action="store_true")
    parser.add_argument("--compact", action="store_true")
    args = parser.parse_args()
    output = args.output.resolve()
    evaluate(args.lab.resolve(), output, args.candidate, args.host, args.profile, args.route)
    if args.compact:
        discard_rebuildable(output)


if __name__ == "__main__":
    main()
