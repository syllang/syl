#!/usr/bin/env python3
"""Compare old and patched compiler phases without combining physical durations."""

import argparse
from collections import Counter
from pathlib import Path

from cost_manifest import HOSTS
from cost_retest_checks import compatible_hosts, read, trial_rows, validate_capture
from meter import digest, rank, write_json
from physical_reuse import check_reference, require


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


def audit(prior, current, base, native):
    new_manifest = read(current / "manifest.json")
    cases = {f"{host}-{profile}" for host, profiles in HOSTS.items() for profile in profiles}
    lock = new_manifest["physical_reference"]
    require(Path(lock["root"]).resolve() == prior, "wrong previous measurement root")
    old_manifest = check_reference(
        prior, Path(lock["audit"]), cases, lock["manifest_sha256"], lock["audit_sha256"],
    )
    require(old_manifest["variants"] == new_manifest["variants"], "candidate source identities changed")
    require(set(new_manifest["workloads"]) == cases, "retest omits or adds workloads")
    before_host, after_host = (read(path / "host.json") for path in (prior, current))
    compatible_hosts(before_host, after_host, base, native)
    results = {}
    rerun = []
    for name, case in new_manifest["workloads"].items():
        require(case.get("count", 7) == 7 and set(case["variants"]) == {"A", "B", "C"}
                and case.get("compare_process_totals") is False,
                f"incomplete paired trials or mixed phase timing for {name}")
        case_result = results[name] = {}
        for candidate in ("A", "B", "C"):
            old = list(trial_rows(prior, name, candidate))
            new = list(trial_rows(current, name, candidate, patched=True))
            compiler_key = "SYLC_C" if candidate == "C" else "SYLC"
            modes = Counter(
                validate_capture(former, patched, compiler_key, before_host["tools"], after_host["tools"])
                for former, patched in zip(old, new, strict=True)
            )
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
            needs_rerun = any(value is not None and value > 15 for value in deltas.values())
            if needs_rerun and name not in rerun:
                rerun.append(name)
            case_result[candidate] = {
                "prior": before, "patched": after, "delta_pct": deltas,
                "rerun_required": needs_rerun,
                "same_defined_observations": outputs_match,
                "physical_evidence_modes": dict(modes),
            }
    return {
        "prior_manifest_sha256": lock["manifest_sha256"],
        "prior_raw_audit_sha256": lock["audit_sha256"],
        "patched_manifest_sha256": digest(current / "manifest.json"),
        "complete": bool(results) and all(
            entry["same_defined_observations"] for case in results.values() for entry in case.values()
        ),
        "rerun_workloads": rerun,
        "samples": results,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--current", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--base-sylc", type=Path, required=True)
    parser.add_argument("--native-sylc", type=Path, required=True)
    args = parser.parse_args()
    report = audit(
        args.prior.resolve(), args.current.resolve(),
        args.base_sylc.resolve(strict=True), args.native_sylc.resolve(strict=True),
    )
    if args.output.exists():
        parser.error("audit output already exists")
    write_json(args.output, report)
    return 0 if report["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
