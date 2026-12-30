"""Run one DMA installation in Syl and Icarus with an independent memory oracle."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from model_test import INPUTS, OUTPUTS, Transcript

DMA = Path(__file__).resolve().parents[2] / "dma" / "dma.syl"


def stimulus(transcript):
    def expect(values):
        return {k: format(v, "b") if v.bit_length() > 63 else v for k, v in values.items()}

    steps = []
    for drive, before, after in transcript.frames:
        steps.append(dict(drive=drive, clocks=[], expect=expect(before)))
        steps.append(dict(clocks=["clk"], expect=expect(after)))
    return steps


def bench(top, n):
    def declare(kind, widths):
        return "\n".join(f"{kind} [{(width or n)-1}:0] {name};"
                         for name, width in widths.items())

    # Flat binary rows avoid host-width truncation and preserve X/Z in readback.
    inputs = ", ".join(INPUTS)
    outputs = ", ".join(OUTPUTS)
    return f"""module test;
reg clk = 0;
{declare("reg", INPUTS)}
{declare("wire", OUTPUTS)}
{top} dut(.*);
integer fd;
reg [{sum(INPUTS.values())-1}:0] row;
initial begin
  fd = $fopen("inputs.txt", "r");
  if (!fd) $fatal(1, "inputs missing");
  while ($fscanf(fd, "%b", row) == 1) begin
    {{{inputs}}} = row;
    #5 $display("%b", {{{outputs}}});
    clk = 1;
    #5 $display("%b", {{{outputs}}});
    clk = 0;
  end
  $finish;
end
endmodule
"""


def readback(log, transcript):
    widths = {name: width or transcript.n for name, width in OUTPUTS.items()}
    rows = [line for line in log.splitlines() if re.fullmatch("[01xz]+", line)]
    if len(rows) != 2 * len(transcript.frames):
        raise AssertionError(f"wrong number of Icarus samples: {len(rows)}")
    memory = transcript.initial.copy()
    for cycle, (drive, before, after) in enumerate(transcript.frames):
        for edge, expected in enumerate((before, after)):
            bits = rows[2 * cycle + edge]
            if len(bits) != sum(widths.values()):
                raise AssertionError(f"bad row width at {cycle}")
            got = {}
            fields = {}
            for name, width in widths.items():
                field, bits = bits[:width], bits[width:]
                fields[name] = field
            for name in sorted(expected):
                field = fields[name]
                if field != format(expected[name], f"0{widths[name]}b"):
                    phase = "post" if edge else "pre"
                    raise AssertionError(f"cycle {cycle} {phase} {name}: "
                                         f"expected {expected[name]}, got {field}")
                got[name] = int(field, 2)
            if not edge and got["req_valid"] and drive["req_ready"] and got["req_write"]:
                memory[got["req_addr"]] = got["req_data"]
    if memory != transcript.expected:
        raise AssertionError("incorrect final memory in RTL")


def run(args, out):
    out = out.resolve()
    out.mkdir(exist_ok=True, parents=True)
    transcript = Transcript(args.channels, args.policy, args.latency, args.seed).generate()
    (out / "stimulus.json").write_text(json.dumps(stimulus(transcript), indent=1))
    (out / "memory.json").write_text(json.dumps(dict(initial=transcript.initial,
                                                    expected=transcript.expected)))
    (out / "inputs.txt").write_text("".join(
        "".join(format(drive[key], f"0{width}b") for key, width in INPUTS.items()) + "\n"
        for drive, _, _ in transcript.frames))
    (out / "dma_test.sv").write_text(bench(args.top.split(".")[-1], args.channels))
    compiler = os.environ.get("SYLC", "sylc")
    if os.sep in compiler:
        compiler = str(Path(compiler).resolve())
    flags = [str(args.source.resolve()), "--top", args.top]
    if args.package_root:
        flags += ["--package-root", str(args.package_root.resolve())]
    if not args.fixed:
        flags += ["--param", f"N={args.channels}", "--param", f"L={args.latency}",
                  "--param", f"RR={str(args.policy == 'rr').lower()}"]
    for label, command in [
        ("native", [compiler, "sim", *flags, "--stimulus", "stimulus.json",
                    "--vcd", "native.vcd", "--backend", "cpu-ref"]),
        ("emit", [compiler, "emit", *flags, "--out", "design.sv", "--source-map", "map.json"]),
        ("compile", ["iverilog", "-g2012", "-s", "test", "-o", "design", "design.sv", "dma_test.sv"]),
        ("rtl", ["vvp", "design"]),
    ]:
        result = subprocess.run(command, cwd=out, capture_output=True, text=True, timeout=120)
        (out / f"{label}.log").write_text(result.stdout + result.stderr)
        if result.returncode:
            raise RuntimeError(f"{label} {result.returncode}: {result.stderr or result.stdout}")
        if label == "rtl":
            readback(result.stdout, transcript)

    summary = dict(n=args.channels, policy=args.policy, latency=args.latency, seed=args.seed,
                   cycles=len(transcript.frames), **transcript.stats)
    (out / "result.json").write_text(json.dumps(summary))
    print(json.dumps(summary))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=DMA)
    parser.add_argument("--package-root", type=Path)
    parser.add_argument("--top", default="DmaFabric")
    parser.add_argument("--fixed", action="store_true", help="omit all top parameter bindings")
    parser.add_argument("--channels", type=int, default=2)
    parser.add_argument("--policy", choices=("rr", "fixed"), default="rr")
    parser.add_argument("--latency", type=int, default=1)
    parser.add_argument("--seed", type=int, default=20261230)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if not (1 <= args.channels <= 255 and 1 <= args.latency <= 255):
        parser.error("channels and latency must be in 1..255")
    with tempfile.TemporaryDirectory() as tmp:
        run(args, args.out or Path(tmp))


if __name__ == "__main__":
    main()
