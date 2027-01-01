#!/usr/bin/env python3
"""Measure a complete flattened xc7 mapped design using a fixed Yosys flow."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess

from meter import digest, write_json


PRIMITIVES = {
    "lut": re.compile(r"LUT[1-6](?:_2)?"),
    "ff": re.compile(r"FD(?:CE|PE|RE|SE)(?:_1)?"),
    "bram18": re.compile(r"RAMB18E1"),
    "bram36": re.compile(r"RAMB36E1"),
    "dsp": re.compile(r"DSP48E1"),
    "io_buffers": re.compile(r"(?:IBUF|OBUF|OBUFT|IOBUF)"),
}


def prepare_flow(top):
    if not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_$]*", top):
        raise ValueError(f"invalid Verilog top {top!r}")
    return (
        "read_verilog -sv -defer -DSYNTHESIS dut.sv\n"
        f"hierarchy -check -simcheck -top {top}\n"
        "proc\nflatten\ntribuf -logic\nopt\n"
        "select -assert-none t:$dlatch t:$adlatch t:$dlatchsr\ncheck -assert\n"
    )


def mapping_script(top):
    return (
        prepare_flow(top)
        + "tee -o logic_path.txt ltp -noff\n"
        + f"synth_xilinx -flatten -family xc7 -top {top}\n"
        + "check -assert\n"
        + "tee -o mapped.json stat -json\n"
    )


def map_rtl(rtl, top, output, yosys):
    output.mkdir(parents=True)
    src = output / "dut.sv"
    shutil.copyfile(rtl, src)
    script = output / "map.ys"
    script.write_text(mapping_script(top))
    tool = Path(shutil.which(yosys) or yosys).resolve(strict=True)
    version = subprocess.run([tool, "-V"], check=True, capture_output=True, text=True).stdout.strip()
    with (output / "yosys.log").open("w") as stream:
        subprocess.run([tool, "-Q", "-s", script.name], cwd=output, stdout=stream,
                       stderr=subprocess.STDOUT, check=True)
    stat = json.loads((output / "mapped.json").read_bytes())
    design = stat["design"]
    by_type = design["num_cells_by_type"]
    metrics = {
        name: sum(count for kind, count in by_type.items() if regex.fullmatch(kind))
        for name, regex in PRIMITIVES.items()
    }
    metrics["bram18_equivalents"] = metrics["bram18"] + metrics["bram36"] * 2
    metrics["total_cells"] = design["num_cells"]
    metrics["rtl_bytes"] = src.stat().st_size
    write_json(output / "tool.json", {
        "yosys_version": version,
        "yosys_sha256": digest(tool),
        "rtl_sha256": digest(src),
        "script_sha256": digest(script),
        "top": top,
        "flow": "xc7 synthesis",
    })
    write_json(output / "metrics.json", metrics)
    return metrics


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rtl", type=Path)
    parser.add_argument("--top", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--yosys", default="yosys")
    args = parser.parse_args()
    print(json.dumps(map_rtl(args.rtl, args.top, args.output, args.yosys)))


if __name__ == "__main__":
    main()
