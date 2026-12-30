"""Run Syl's interactive four-state engine on the exact RTL drive sequence."""
import json
from pathlib import Path
import subprocess


def rpc(child, **request):
    child.stdin.write(json.dumps(request) + "\n")
    child.stdin.flush()
    reply = json.loads(child.stdout.readline())
    if not reply["ok"]:
        raise RuntimeError(reply)
    return reply


def make_adapter(cmd, top, output):
    with subprocess.Popen(cmd, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        hello = json.loads(child.stdout.readline())
        rpc(child, op="close")
    if child.returncode or hello["schema_version"] != 1:
        raise RuntimeError(hello)
    (output / "native.json").write_text(json.dumps(hello, indent=2))
    inputs, outputs = [], []
    for p in hello["ports"]:
        if not p["clock"]:
            (inputs if p["direction"] == "in" else outputs).append(p["name"])
    with (output / "ports.hpp").open("w") as f:
        print(f'#include "V{top}.h"\nusing Dut = V{top};', file=f)
        print('void sample(std::ostream& f, Dut& d, bool pre) {', file=f)
        for p in inputs:
            print(f"    if (pre) f << unsigned(d.{p}) << ' ';", file=f)
        for p in outputs:
            print(f"    f << unsigned(d.{p}) << ' ';", file=f)
        print(r"    f << '\n';", file=f)
        print("}", file=f)
    return inputs, outputs


def crosscheck(cmd, folder, ports, inject_x=False):
    inputs, outputs = ports
    counts = [0, 0]
    with subprocess.Popen(cmd, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        hello = json.loads(child.stdout.readline())
        if hello != json.loads((folder.parent / "native.json").read_text()):
            raise ValueError("source or configuration changed during build")
        lines = (folder / "ports.txt").read_text().splitlines()
        if len(lines) != 2 * (folder / "inputs.bin").stat().st_size:
            raise ValueError("truncated crosscheck")
        try:
            for index, line in enumerate(lines):
                cycle, post = divmod(index, 2)
                row = list(map(int, line.split()))
                if post:
                    op = {"clocks": ["clk"]}
                else:
                    drive = dict(zip(inputs, (format(n, "b") for n in row)))
                    row = row[len(inputs):]
                    op = {"drive": drive}
                values = rpc(child, op="step", read=outputs, **op)["values"]
                if not index:  # Pre-reset registers and outputs are intentionally unknown.
                    continue
                if index == 2 and inject_x:
                    values[outputs[0]] = "x"
                for port, expected in zip(outputs, row, strict=True):
                    bits = values[port]
                    if set(bits) - set("01") or int(bits, 2) != expected:
                        error = dict(cycle=cycle, phase="post" if post else "pre",
                                     port=port, native=bits, rtl=expected)
                        (folder / "native-first.json").write_text(json.dumps(error))
                        raise ValueError(error)
                    counts[post] += 1
        finally:
            rpc(child, op="close")
    if child.returncode:
        raise RuntimeError(child.returncode)
    return dict(pre=counts[0], post=counts[1], cycles=len(lines)//2)
