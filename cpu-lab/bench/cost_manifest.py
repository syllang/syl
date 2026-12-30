#!/usr/bin/env python3
"""Create the registered serial seven-trial A/B/C comparison manifest."""

import argparse
from pathlib import Path

from meter import write_json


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


def make(identities, hosts):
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
    return {"version": 1, "variants": variants, "workloads": workloads}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in "abc":
        parser.add_argument("--revision-" + name, required=True)
    parser.add_argument("--host", choices=HOSTS, action="append")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    identities = {name: getattr(args, "revision_" + name.lower()) for name in "ABC"}
    if any(len(value) != 40 or not all(c in "0123456789abcdef" for c in value) for value in identities.values()):
        parser.error("candidate revisions must be full 40-character commit IDs")
    if args.output.exists():
        parser.error("manifest already exists")
    write_json(args.output, make(identities, args.host or HOSTS))


if __name__ == "__main__":
    main()
