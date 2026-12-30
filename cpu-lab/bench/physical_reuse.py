"""Verify evidence identity before citing measurements from an older physical run."""

import hashlib
import json
from pathlib import Path
import shutil

from meter import digest
from physical import CLOCK_SDC, route_arguments, synthesis_script
from xc7 import mapping_script


RESOURCE_METRICS = (
    "lut", "ff", "bram18", "bram36", "bram18_equivalents", "dsp", "io_buffers", "total_cells", "rtl_bytes",
    "ecp5_lut_sites", "ecp5_ff", "ecp5_bram18", "ecp5_dsp_mult", "ecp5_dsp_alu", "worst_slack_ns", "fmax_mhz",
)
SEALED = (
    "design.sv", "metrics.json", "workload.json", "endpoint.json", "rtl/sv.jsonl",
    "xc7/mapped.json", "xc7/tool.json", "ecp5/report.json", "ecp5/tools.json",
)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read_json(path):
    return json.loads(path.read_bytes())


def drive_bytes(rows):
    return json.dumps([(row["cycle"], row["drive"]) for row in rows],
                      sort_keys=True, separators=(",", ":")).encode()


def verify_seal(sample):
    old = sample / "inputs/trial"
    trial = read_json(sample / "trial.json")
    require(trial["ok"], "previous trial failed")
    inventory = {name: digest(old / name) for name in SEALED}
    require(
        all(trial["outputs"].get("trial/" + name) == value for name, value in inventory.items()),
        "previous physical evidence hashes differ from its trial record",
    )
    return old, inventory


def route_identity(previous, top, yosys, nextpnr, seed):
    mapped = read_json(previous / "xc7/tool.json")
    routed = read_json(previous / "ecp5/tools.json")
    before = [previous / "xc7/map.ys", previous / "ecp5/map.ys", previous / "ecp5/clock.sdc"]
    expected = [mapping_script(top), synthesis_script(top), CLOCK_SDC]
    require(all(path.read_bytes() == text.encode() for path, text in zip(before, expected, strict=True)),
            "mapped flow, routed flow or exact clock constraint changed")
    require(mapped["top"] == top == routed["top"] and routed["seed"] == seed,
            "mapped or routed top/seed changed")
    yosys_hash = digest(Path(shutil.which(yosys) or yosys).resolve(strict=True))
    router_hash = digest(Path(shutil.which(nextpnr) or nextpnr).resolve(strict=True))
    require(yosys_hash == mapped["yosys_sha256"] == routed["synthesis"]["sha256"]
            and router_hash == routed["place_route"]["sha256"],
            "synthesis or placement tool identity changed")
    require(routed["place_route"]["argv"][1:] == route_arguments(nextpnr)[1:]
            and routed["synthesis"]["argv"][1:] == ["-Q", "-s", "map.ys"],
            "physical executable options changed")
    require(mapped["script_sha256"] == digest(before[0])
            and routed["sdc_sha256"] == digest(before[2]),
            "previous flow or clock constraint provenance differs")
    return {
        "xc7_script_sha256": digest(before[0]), "ecp5_script_sha256": digest(before[1]),
        "sdc_sha256": digest(before[2]), "yosys_sha256": yosys_hash, "route_tool_sha256": router_hash,
    }


def reused_measurements(sample, current, top, config, seed, rows, yosys, nextpnr):
    """On any mismatch, return a reason and let the caller perform new mapping."""
    try:
        prior, inventory = verify_seal(sample)
        rtl_sha = digest(current / "design.sv")
        require(rtl_sha == inventory["design.sv"], "emitted RTL bytes changed")
        prior_work = read_json(prior / "workload.json")
        require(prior_work["seed"] == seed and prior_work["config"] == config,
                "stimulus seed or effective configuration changed")
        previous_sources = read_json(prior / "endpoint.json")["source"]
        require(previous_sources == read_json(current / "endpoint.json")["source"],
                "hardware source inputs changed")
        prior_rows = [json.loads(line) for line in (prior / "rtl/sv.jsonl").read_text().splitlines()]
        drive = drive_bytes(rows)
        require(drive == drive_bytes(prior_rows), "actual waveform stimulus changed")
        identity = route_identity(prior, top, yosys, nextpnr, seed)
        prior_mapping = read_json(prior / "xc7/tool.json")
        prior_route = read_json(prior / "ecp5/tools.json")
        require(rtl_sha == prior_mapping["rtl_sha256"] == prior_route["rtl_sha256"],
                "previous physical report used different RTL")
        previous = read_json(prior / "metrics.json")
        metrics = {name: previous[name] for name in RESOURCE_METRICS}
        return metrics, {
            "mode": "cited", "previous_trial": str(sample), "previous_inputs_sha256": inventory,
            "rtl_sha256": rtl_sha, "sources": previous_sources, "top": top, "seed": seed,
            "drive_sha256": hashlib.sha256(drive).hexdigest(), **identity,
        }
    except (OSError, ValueError, KeyError, TypeError) as error:
        return None, {"mode": "measured", "previous_trial": str(sample), "reason": str(error)}
