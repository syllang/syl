#!/usr/bin/env python3
"""Create the registered serial seven-trial A/B/C comparison manifest."""

import argparse
import json
from pathlib import Path

from meter import write_json
from physical_reuse import RESOURCE_METRICS


INPUTS = [
    "bench", "tools/matrix", "manual", "profiles/b", "profiles/c", "cores",
    "dma", "packages", "extensions", "tests/oracle", "events",
]
METRICS = [
    "compile_ms", "compile_peak_rss_kib", "synth_ms", "native_cycles_sec", "rtl_cycles_sec_including_build",
    "retired_sec", "event_bytes", "authored_lines", "authored_files", "assembly_commands",
    "lut", "ff", "bram18_equivalents", "dsp", "io_buffers", "total_cells", "rtl_bytes",
    "ecp5_synth_ms", "route_ms", "ecp5_lut_sites", "ecp5_ff", "ecp5_bram18", "ecp5_dsp_mult",
    "ecp5_dsp_alu", "worst_slack_ns", "fmax_mhz", "events_sec_at_fmax",
]
HOSTS = {"V0": ("base", "sync"), "P0": ("base", "sync"), "D": ("base", "fixed")}


def make(identities, hosts, reuse_from=None):
    variants = {name: {"revision": commit} for name, commit in identities.items()}
    workloads = {}
    for host in hosts:
        for profile in HOSTS[host]:
            workloads[f"{host}-{profile}"] = {
                "kind": "heavy",
                "timeout_s": 300,
                "inputs": INPUTS,
                "equal_outputs": ["trial/comparison.json"],
                "outputs": [
                    "trial/design.sv", "trial/metrics.json", "trial/workload.json",
                    "trial/native.jsonl", "trial/rtl/sv.jsonl",
                    "trial/endpoint.json", "trial/xc7/mapped.json", "trial/xc7/tool.json",
                    "trial/ecp5/report.json", "trial/ecp5/tools.json", "trial/rebuildable_digests.json",
                ],
                "required_metrics": METRICS,
                "metrics_file": "trial/metrics.json",
                "reference": "A",
                "regression_p50_metrics": ["compile_ms", "synth_ms"],
                "regression_max_metrics": ["compile_peak_rss_kib"],
                "variants": {
                    candidate: {
                        "argv": [
                            "python3", "-B", "bench/cost.py", "--lab", ".", "--output", "trial",
                            "--candidate", candidate, "--host", host, "--profile", profile, "--route", "--compact",
                        ],
                    } for candidate in variants
                },
            }
    if reuse_from is not None:
        for case, workload in workloads.items():
            workload["compare_process_totals"] = False
            workload["required_metrics"] = [
                "compile_ms", "compile_peak_rss_kib", "native_ms", "rtl_sim_ms",
                "native_cycles_sec", "rtl_cycles_sec_including_build", "retired_sec", "event_bytes",
                "authored_lines", "authored_files", "assembly_commands", "events_sec_at_fmax",
                *RESOURCE_METRICS,
            ]
            workload["regression_p50_metrics"] = ["compile_ms", "native_ms", "rtl_sim_ms"]
            workload["outputs"] = [
                "trial/design.sv", "trial/metrics.json", "trial/workload.json",
                "trial/native.jsonl", "trial/rtl/sv.jsonl", "trial/endpoint.json",
                "trial/physical-evidence.json", "trial/rebuildable_digests.json",
            ]
            for variant in workload["variants"].values():
                variant["argv"].extend(["--reuse-sample", str(reuse_from / case / "{sample}")])
    return {"version": 1, "variants": variants, "workloads": workloads}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in "abc":
        parser.add_argument("--revision-" + name, required=True)
    parser.add_argument("--host", choices=HOSTS, action="append")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--reuse-physical-from", type=Path)
    parser.add_argument("--physical-audit", type=Path)
    args = parser.parse_args()
    identities = {name: getattr(args, "revision_" + name.lower()) for name in "ABC"}
    if any(len(value) != 40 or not all(c in "0123456789abcdef" for c in value) for value in identities.values()):
        parser.error("candidate revisions must be full 40-character commit IDs")
    if args.output.exists():
        parser.error("manifest already exists")
    prior = args.reuse_physical_from
    if prior is not None:
        if args.physical_audit is None:
            parser.error("provide the successful raw audit for --reuse-physical-from")
        report = json.loads(args.physical_audit.read_bytes())
        prior_manifest = json.loads((prior / "manifest.json").read_bytes())
        if not report.get("complete") or prior_manifest.get("variants") != {
            name: {"revision": value} for name, value in identities.items()
        }:
            parser.error("previous matrix audit or source revisions do not match")
        prior = prior.resolve()
    elif args.physical_audit is not None:
        parser.error("--physical-audit requires --reuse-physical-from")
    write_json(args.output, make(identities, args.host or HOSTS, prior))


if __name__ == "__main__":
    main()
