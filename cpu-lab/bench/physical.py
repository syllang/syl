#!/usr/bin/env python3
"""Measure real out-of-context ECP5 timing with a fixed 25 MHz clock."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
from time import monotonic_ns

from meter import digest, write_json
from xc7 import prepare_flow


def invoke(argv, directory, name):
    tool = Path(shutil.which(argv[0]) or argv[0]).resolve(strict=True)
    started = monotonic_ns()
    with (directory / name).open("wb") as log:
        subprocess.run([tool, *argv[1:]], cwd=directory, stdout=log,
                       stderr=subprocess.STDOUT, check=True)
    duration = (monotonic_ns() - started) / 1e6
    return duration, {"executable": str(tool), "sha256": digest(tool), "argv": argv}


CLOCK_SDC = "create_clock -name clk -period 40 [get_ports clk]\n"


def synthesis_script(top):
    return prepare_flow(top) + f"synth_ecp5 -top {top} -json synthesis.json\ncheck -assert\n"


def route_arguments(nextpnr):
    return [
        nextpnr, "--85k", "--package", "CABGA756", "--speed", "8", "--out-of-context",
        "--json", "synthesis.json", "--write", "placed.json", "--report", "report.json",
        "--sdc", "clock.sdc", "--seed", "2026", "--timing-allow-fail", "--threads", "1",
    ]


def route_rtl(rtl, top, output, yosys, nextpnr, events_per_cycle):
    output.mkdir(parents=True)
    shutil.copyfile(rtl, output / "dut.sv")
    (output / "map.ys").write_text(synthesis_script(top))
    sdc = output / "clock.sdc"
    sdc.write_text(CLOCK_SDC)
    synth, synthesizer = invoke([yosys, "-Q", "-s", "map.ys"], output, "map.log")
    route, router = invoke(route_arguments(nextpnr), output, "route.log")
    stat = json.loads((output / "report.json").read_bytes())
    clock = stat["fmax"]["clk"]
    synchronous = [
        sum(segment["delay"] for segment in path["path"])
        for path in stat["critical_paths"]
        if path["from"] == "posedge clk" and path["to"] == "posedge clk"
    ]
    if set(stat["fmax"]) != {"clk"} or clock["constraint"] != 25 or not synchronous:
        raise ValueError("expected a constrained single rising-edge clock path")
    counts = stat["utilization"]
    metrics = {
        "ecp5_synth_ms": synth,
        "route_ms": route,
        "ecp5_lut_sites": counts["TRELLIS_COMB"]["used"],
        "ecp5_ff": counts["TRELLIS_FF"]["used"],
        "ecp5_bram18": counts["DP16KD"]["used"],
        "ecp5_dsp_mult": counts["MULT18X18D"]["used"],
        "ecp5_dsp_alu": counts["ALU54B"]["used"],
        "worst_slack_ns": 40 - max(synchronous),
        "fmax_mhz": clock["achieved"],
        "events_sec_at_fmax": events_per_cycle * clock["achieved"] * 1e6,
    }
    write_json(output / "metrics.json", metrics)
    write_json(output / "tools.json", {
        "synthesis": synthesizer, "place_route": router, "sdc_sha256": digest(sdc),
        "seed": 2026, "top": top, "rtl_sha256": digest(output / "dut.sv"),
        "boundary": "out-of-context common clock, no board I/O",
    })
    return metrics


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rtl", type=Path)
    parser.add_argument("--top", required=True)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--yosys", default="yosys")
    parser.add_argument("--nextpnr", default="nextpnr-ecp5")
    parser.add_argument("--events-per-cycle", required=True, type=float)
    args = parser.parse_args()
    result = route_rtl(args.rtl, args.top, args.output, args.yosys, args.nextpnr, args.events_per_cycle)
    print(json.dumps(result))


if __name__ == "__main__":
    main()
