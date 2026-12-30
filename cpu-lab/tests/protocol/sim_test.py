"""Play the same vectors into four-state Syl and Icarus with pre/post edge checks."""

import csv
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from formal_test import LAB, SYLC, args, cases
from model_test import SEED, model


def pack(widths, row):
    return "".join(f"{int(row.get(key, 0)):0{width}b}" for key, width in widths.items())


def bench(top, ins, outs, count):
    declarations = [
        f"{kind} [{width-1}:0] {key};" for kind, ports in (("reg", ins), ("wire", outs))
        for key, width in ports.items()
    ]
    return f"""module ProtocolTest;
    reg clk;
    integer i;
    reg [{sum(ins.values()) + 2 * sum(outs.values()) - 1}:0] vectors [0:{count-1}];
    reg [{sum(outs.values()) - 1}:0] expected_pre, expected_post;
    {' '.join(declarations)}
    wire [{sum(outs.values()) - 1}:0] observed = {{{','.join(outs)}}};
    {top} dut(.*);
    initial begin
        $dumpfile("rtl.vcd");
        $dumpvars(0, dut);
        $readmemb("vectors.txt", vectors);
        clk = 0;
        for (i=0; i<{count}; i=i+1) begin
            {{{','.join(ins)}, expected_pre, expected_post}} = vectors[i];
            #1;
            if (i > 0 && observed !== expected_pre)
                $fatal(1, "edge %0d pre %b expected %b", i, observed, expected_pre);
            clk = 1;
            #1;
            if (observed !== expected_post)
                $fatal(1, "edge %0d post %b expected %b", i, observed, expected_post);
            clk = 0;
            #1;
        end
        $finish;
    end
endmodule
"""


def run(work, top, source, params):
    ins, outs, transition, vectors = model(source, params)
    samples = []
    stimulus = []
    records = []
    for index, row in enumerate(vectors):
        drive = {key: int(row.get(key, 0)) for key in ins}
        pre = {k: int(v) for k, v in transition(**drive).items()}
        post = {k: int(v) for k, v in transition(**drive, update=False).items()}
        if set(outs) != set(pre) or set(outs) != set(post):
            raise ValueError("incomplete reference")
        samples.append([index, *drive.values(), *[pre[k] if index else "" for k in outs],
                        *[post[k] for k in outs]])
        if index:
            stimulus.append(dict(drive=drive, clocks=[], expect=pre))
        stimulus.append(dict(drive=drive, clocks=["clk"], expect=post))
        records.append(pack(ins, drive) + pack(outs, pre) + pack(outs, post))
    if post.get("busy") or post.get("occupied") or post.get("down_valid"):
        raise RuntimeError("undrained model")
    work.mkdir(parents=True)
    with (work / "edges.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["cycle", *ins, *("pre_" + k for k in outs), *("post_" + k for k in outs)])
        writer.writerows(samples)
    (work / "sim.json").write_text(json.dumps(stimulus))
    (work / "vectors.txt").write_text("\n".join(records) + "\n")
    (work / "bench_test.sv").write_text(bench(top, ins, outs, len(records)))
    options = args(top, source, params)
    subprocess.run([SYLC, "sim", *options, "--fail-on-x", "--stimulus", work / "sim.json",
                    "--vcd", work / "syl.vcd"], check=True, cwd=LAB)
    subprocess.run([SYLC, *options, "--out", work / "dut.sv"], check=True, cwd=LAB)
    subprocess.run(["iverilog", "-g2012", "-DSYNTHESIS", "-s", "ProtocolTest", "-o", "sim",
                    "dut.sv", "bench_test.sv"], check=True, cwd=work)
    subprocess.run(["vvp", "sim"], check=True, cwd=work)
    print("PASS", work.name, "seed", SEED, "edges", len(records), flush=True)


if __name__ == "__main__":
    for label, top, source, params, _ in cases():
        run(Path(sys.argv[1]).resolve() / label, top, source, params)
