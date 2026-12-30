#!/usr/bin/env python3
"""Compare old and patched compiler phases without combining physical durations."""

import argparse
from collections import Counter
import json
from pathlib import Path

from meter import digest, rank, write_json


def read(path):
    return json.loads(path.read_bytes())


def trial_rows(result, name, candidate, count):
    for index in range(1, count + 1):
        folder = result / name / f"{index:03d}-{candidate}"
        record = read(folder / "trial.json")
        design = folder / "inputs/trial"
        if not record["ok"]:
            raise ValueError(f"invalid measured trial {folder}")
        yield record, design


def profile_summary(samples):
    summary = {
        "compile_ms": [], "compile_peak_rss_kib": [],
        "native_ms": [], "rtl_sim_ms": [],
    }
    for record, paths in samples:
        values = record["metrics"]
        workload = read(paths / "workload.json")
        summary["compile_ms"].append(values["compile_ms"])
        summary["compile_peak_rss_kib"].append(values["compile_peak_rss_kib"])
        # Workload records supply the older capture's exact simulation timings.
        summary["native_ms"].append(workload["native_seconds"] * 1e3)
        summary["rtl_sim_ms"].append(workload["rtl_seconds_including_build"] * 1e3)
    return {
        name: {"p50": rank(values, 50), "p95": rank(values, 95), "max": max(values)}
        for name, values in summary.items()
    }


def audit(prior, current):
    old_manifest = read(prior / "manifest.json")
    new_manifest = read(current / "manifest.json")
    if old_manifest["variants"] != new_manifest["variants"]:
        raise ValueError("candidate source identities changed across compiler retest")
    results = {}
    for name, case in new_manifest["workloads"].items():
        old_case = old_manifest["workloads"][name]
        count = case.get("count", 7)
        if count != old_case.get("count", 7) or case.get("compare_process_totals", True):
            raise ValueError(f"sample count or separate phase rule mismatch for {name}")
        case_result = results[name] = {}
        for candidate in sorted(case["variants"]):
            old = list(trial_rows(prior, name, candidate, count))
            new = list(trial_rows(current, name, candidate, count))
            modes = Counter(read(path / "physical-evidence.json")["mode"] for _, path in new)
            outputs_match = all(
                digest(before / "comparison.json") == digest(after / "comparison.json")
                for (_, before), (_, after) in zip(old, new, strict=True)
            )
            before, after = profile_summary(old), profile_summary(new)
            deltas = {}
            for metric, original in before.items():
                field = "max" if metric.endswith("_kib") else "p50"
                value = original[field]
                deltas[metric] = (after[metric][field] / value - 1) * 100 if value else None
            case_result[candidate] = {
                "prior": before, "patched": after, "delta_pct": deltas,
                "rerun_required": any(value is not None and value > 15 for value in deltas.values()),
                "same_defined_observations": outputs_match,
                "physical_evidence_modes": dict(modes),
            }
    return {
        "prior_manifest_sha256": digest(prior / "manifest.json"),
        "patched_manifest_sha256": digest(current / "manifest.json"),
        "complete": bool(results) and all(
            entry["same_defined_observations"] for case in results.values() for entry in case.values()
        ),
        "samples": results,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--current", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    report = audit(args.prior.resolve(), args.current.resolve())
    if args.output.exists():
        parser.error("audit output already exists")
    write_json(args.output, report)
    return 0 if report["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
