#!/usr/bin/env python3
"""Create the registered serial seven-trial A/B/C comparison manifest."""

import argparse
from pathlib import Path

from meter import write_json
from physical_reuse import RESOURCE_METRICS, check_reference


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
                "trial/physical-evidence.json", "trial/rebuildable_digests.json", "trial/rtl/report.json",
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
    parser.add_argument("--previous-manifest-sha256")
    parser.add_argument("--physical-audit-sha256")
    args = parser.parse_args()
    identities = {name: getattr(args, "revision_" + name.lower()) for name in "ABC"}
    if any(len(value) != 40 or not all(c in "0123456789abcdef" for c in value) for value in identities.values()):
        parser.error("candidate revisions must be full 40-character commit IDs")
    if args.output.exists():
        parser.error("manifest already exists")
    prior = args.reuse_physical_from
    lock_values = (args.physical_audit, args.previous_manifest_sha256, args.physical_audit_sha256)
    cases = [f"{host}-{profile}" for host, profiles in HOSTS.items() for profile in profiles]
    if prior is not None and not all(lock_values):
        parser.error("provide the raw audit and both previous-source hashes for physical evidence reuse")
    if prior is None and any(lock_values):
        parser.error("previous physical evidence options require --reuse-physical-from")
    manifest = make(identities, args.host or HOSTS, prior.resolve() if prior is not None else None)
    if prior is not None:
        audit_path = args.physical_audit.resolve()
        locked = check_reference(prior.resolve(), audit_path, cases,
                                 args.previous_manifest_sha256, args.physical_audit_sha256)
        if locked["variants"] != manifest["variants"]:
            parser.error("previous source revisions do not match")
        manifest["physical_reference"] = {
            "root": str(prior.resolve()), "manifest_sha256": args.previous_manifest_sha256,
            "audit": str(audit_path), "audit_sha256": args.physical_audit_sha256,
        }
    write_json(args.output, manifest)


if __name__ == "__main__":
    main()
