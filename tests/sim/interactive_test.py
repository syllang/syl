#!/usr/bin/env python3
"""Compare a software model, offline stimuli, interactive simulation and optional RTL.

Run with Python 3.10 or newer and a built sylc. Pass --rtl for Icarus.
To rerun a particular trajectory use, for example,
  --cell SyncFifo --width 65 --depth 3 --cycles 256 --seed 42
"""
from __future__ import annotations

import argparse
from collections import deque
import json
from pathlib import Path
import random
import subprocess
import tempfile
from threading import Timer


ROOT = Path(__file__).resolve().parents[2]
CELLS = {"SkidBuffer": "skid", "SyncFifo": "fifo", "Delay": "pipeline"}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def bits(width, n):
    return format(int(n), f"0{width}b")


def readings(top, width, depth, cycles, seed):
    """Yield inputs, settled outputs, and internal invariants at each edge."""
    rng = random.Random(seed)
    queue = deque()
    pending = None
    for i in range(cycles):
        rst = i == 0 or (i > 12 and rng.randrange(41) == 0)
        word = rng.getrandbits(width)
        drive = {"rst": bits(1, rst)}
        output, internal = {}, {}
        if top == "Delay":
            stall = rng.randrange(3) == 0
            flush = rng.randrange(13) == 0
            present = rng.randrange(3) != 0
            drive.update(payload=bits(width, word), present=bits(1, present),
                         stall=bits(1, stall), flush=bits(1, flush))
            if rst or flush:
                queue = deque([None] * depth)
            elif not stall:
                queue.popleft()
                queue.append(word if present else None)
            output["valid"] = bits(1, queue[0] is not None)
            if queue[0] is not None:
                output["delayed"] = bits(width, queue[0])
            # mid carries the word exiting the left LATENCY // 2 stages.
            if depth > 1:
                middle = queue[depth - depth // 2]
                internal["gen_if_1.mid_valid"] = bits(1, middle is not None)
                if middle is not None:
                    internal["gen_if_1.mid"] = bits(width, middle)
        elif top == "SyncFifo":
            push, pop = rng.getrandbits(1), rng.getrandbits(1)
            drive.update(push=bits(1, push), pop=bits(1, pop), wdata=bits(width, word))
            if rst:
                queue.clear()
            else:
                accepted = push and len(queue) < depth
                if pop and queue:
                    queue.popleft()
                if accepted:
                    queue.append(word)
            output.update(full=bits(1, len(queue) == depth), empty=bits(1, not queue),
                          count=bits(depth.bit_length(), len(queue)),
                          rdata=bits(width, queue[0] if queue else 0))
            internal["used"] = output["count"]
        else:
            if pending is None and rng.randrange(4):
                pending = word
            # A feedback sink consumes only when offered data on every
            # fourth sample. The other edges randomly backpressure it.
            ready = bool(queue) if i % 4 == 3 else rng.randrange(3) != 0
            drive.update(up_payload=bits(width, pending or 0),
                         up_valid=bits(1, pending is not None), down_ready=bits(1, ready))
            if rst:
                queue.clear()
                pending = None
            else:
                accepted = pending is not None and len(queue) < 2
                if ready and queue:
                    queue.popleft()
                if accepted:
                    queue.append(pending)
                    pending = None
            output.update(up_ready=bits(1, len(queue) < 2), down_valid=bits(1, bool(queue)))
            internal.update(full=bits(1, len(queue) == 2), valid=bits(1, bool(queue)))
            if queue:
                output["down_payload"] = internal["head"] = bits(width, queue[0])
            if len(queue) == 2:
                internal["tail"] = bits(width, queue[1])
        yield drive, output, internal


def command(sylc, op, top, width, depth):
    args = [sylc, op, f"examples/std/{CELLS[top]}.syl", "--top", top, "--param", f"T_WIDTH={width}"]
    if top != "SkidBuffer":
        param = "DEPTH" if top == "SyncFifo" else "LATENCY"
        args.extend(["--param", f"{param}={depth}"])
    return args


def run(args, cwd=ROOT):
    p = subprocess.run(args, cwd=cwd, text=True, capture_output=True, timeout=60)
    require(p.returncode == 0, f"{args}: {p.returncode}\n{p.stdout}\n{p.stderr}")
    return p.stdout


def offline(sylc, top, width, depth, vectors, folder):
    steps = [{"drive": d, "expect": e, "clocks": ["clk"]} for d, e, _ in vectors]
    recipe = folder / "stimulus_test.json"
    recipe.write_text(json.dumps(steps), encoding="utf-8")
    run([*command(sylc, "sim", top, width, depth), "--stimulus", recipe])


def rtl(sylc, top, width, depth, vectors, folder):
    """Use a four-state comparison in Icarus, masking invalid data words only."""
    run([*command(sylc, "emit", top, width, depth), "--out", folder / "design.sv"])
    inputs = {key: len(value) for key, value in vectors[0][0].items()}
    # A short run may never make a long pipeline valid. Always declare the
    # complete interface, independently of the data words being checked.
    outputs = {
        "SkidBuffer": {"up_ready": 1, "down_valid": 1, "down_payload": width},
        "SyncFifo": {"full": 1, "empty": 1, "count": depth.bit_length(), "rdata": width},
        "Delay": {"valid": 1, "delayed": width},
    }[top]
    port_width = sum(outputs.values())
    line_width = sum(inputs.values()) + 2 * port_width
    with (folder / "samples.txt").open("w", encoding="ascii") as f:
        for drive, expected, _ in vectors:
            ins = "".join(drive[key] for key in inputs)
            mask = "".join(("1" if key in expected else "0") * n for key, n in outputs.items())
            out = "".join(expected.get(key, "0" * n) for key, n in outputs.items())
            print(ins + mask + out, file=f)
    lines = ["module bench;", "reg clk=0;", "integer i;"]
    lines.extend(f"reg [{n-1}:0] {key};" for key, n in inputs.items())
    lines.extend(f"wire [{n-1}:0] {key};" for key, n in outputs.items())
    lines.append(f"reg [{line_width-1}:0] samples [0:{len(vectors)-1}];")
    lines.append(f"reg [{port_width-1}:0] mask, expected;")
    lines.append(f"wire [{port_width-1}:0] actual = {{" + ",".join(outputs) + "};")
    lines.extend([f"{top} dut(.*);", "initial begin", '$readmemb("samples.txt",samples);',
                  f"for (i=0;i<{len(vectors)};i=i+1) begin",
                  "{" + ",".join(inputs) + ",mask,expected}=samples[i];",
                  "#1; clk=1; #1; clk=0; #1;",
                  "if ((actual & mask) !== expected)",
                  '$fatal(1, "edge %d got %b mask %b want %b", i+1,actual,mask,expected);',
                  "end", '$display("PASS");', "end", "endmodule"])
    (folder / "bench_test.sv").write_text("\n".join(lines) + "\n", encoding="ascii")
    run(["iverilog", "-g2012", "-s", "bench", "-o", "bench.vvp", "design.sv", "bench_test.sv"], folder)
    require("PASS" in run(["vvp", "bench.vvp"], folder), "RTL run did not finish")


def interactive(sylc, top, width, depth, vectors, folder):
    cmd = [*command(sylc, "sim", top, width, depth), "--interactive"]
    with (folder / "live.log").open("w+", encoding="utf-8") as log:
        with subprocess.Popen(cmd, cwd=ROOT, text=True, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=log) as proc:

            def exchange(request=None):
                if request is not None:
                    print(json.dumps(request), file=proc.stdin, flush=True)
                line = proc.stdout.readline()
                if not line:
                    log.seek(0)
                    raise RuntimeError(f"unexpected EOF on {request}: {log.read()}")
                return json.loads(line)

            watchdog = Timer(60, proc.kill)
            watchdog.start()
            try:
                greeting = exchange()
                require(greeting["event"] == "ready" and greeting["schema_version"] == 1, greeting)
                require(greeting["top"] == top, f"expected {top}, got {greeting}")
                last = {}
                for i, (drive, output, internal) in enumerate(vectors, 1):
                    if top == "SkidBuffer" and i % 4 == 0:
                        # Drive from a real response, without changing the
                        # offline and Icarus copies of this seed's vectors.
                        drive = dict(drive, down_ready=last["down_valid"])
                    expected = {**output, **internal}
                    reply = exchange({"op": "step", "drive": drive, "clocks": ["clk"],
                                      "read": list(expected), "expect": expected})
                    require(reply.get("ok") is True and reply["cycle"] == reply["step"] == i
                            and reply["values"] == expected, f"edge {i}: {reply} expected {expected}")
                    last = reply["values"]
                    if internal and i % 11 == 0:
                        peek = exchange({"op": "peek", "read": list(internal)})
                        require(peek["cycle"] == peek["step"] == i and peek["values"] == internal,
                                f"unsteady peek at {i}: {peek}")
                require(exchange({"op": "close"})["ok"] is True, "close failed")
                require(proc.wait(timeout=10) == 0, "interactive exit")
            finally:
                watchdog.cancel()
                if proc.poll() is None:
                    proc.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sylc", type=Path, default=ROOT / "target/debug/sylc")
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--cycles", type=int, default=128)
    parser.add_argument("--cell", choices=CELLS)
    parser.add_argument("--width", type=int, help="payload width override")
    parser.add_argument("--depth", type=int, help="FIFO depth or pipeline latency override")
    parser.add_argument("--rtl", action="store_true")
    parser.add_argument("--offline-only", action="store_true")
    args = parser.parse_args()
    if any(n is not None and n < 1 for n in (args.cycles, args.width, args.depth)):
        parser.error("cycles, width and depth must be positive")
    if args.cell == "SkidBuffer" and args.depth not in (None, 2):
        parser.error("SkidBuffer always has two slots")
    checks = [offline]
    if args.rtl:
        checks.append(rtl)
    if not args.offline_only:
        checks.append(interactive)
    for top, width, depth in [("SkidBuffer", 65, 2), ("SyncFifo", 9, 3), ("Delay", 8, 5)]:
        if args.cell and args.cell != top:
            continue
        width = args.width or width
        if top != "SkidBuffer":
            depth = args.depth or depth
        vectors = list(readings(top, width, depth, args.cycles, args.seed))
        with tempfile.TemporaryDirectory() as tmp:
            for check in checks:
                check(args.sylc.resolve(), top, width, depth, vectors, Path(tmp))
        print(f"PASS {top} width={width} depth={depth} seed={args.seed} cycles={args.cycles}")


if __name__ == "__main__":
    main()
