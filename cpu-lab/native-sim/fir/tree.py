"""Generate complete and partitioned wrappers around the repository FixedFir3."""
from pathlib import Path
import hashlib
import json
import subprocess

ROOT = Path(__file__).resolve().parents[3]
BASE = "c0593114645a06e921679ed6002deb2d1c9e6f81"
BLOBS = {
    "examples/dsp/fir3.syl": "987063684a6adc158afaeb7d69d5c730028e2168",
    "examples/std/fixed.syl": "62b867f5352eabaa0d96bc3222c7ce2c38ed8dcb",
}


def identity():
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()

    for path, blob in BLOBS.items():
        if git("hash-object", path) != blob or git("rev-parse", BASE + ":" + path) != blob:
            raise ValueError(f"unexpected FIR source {path}")
    return dict(base=BASE, source_blobs=BLOBS, head=git("rev-parse", "HEAD"),
                lock_sha256=hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest())


def spans(depth, n):
    count = (1 << depth) - 1
    if depth not in (2, 5) or n not in (1, 2, 4, 8) or n > count:
        raise ValueError("use depth 2 with 1/2 workers or depth 5 with 1/2/4/8")
    return [range(1 + count*i//n, 1 + count*(i+1)//n) for i in range(n)]


def ports(span, limit, debug):
    inputs = [i for i in span if i // 2 not in span]
    links = [j for i in span for j in (2*i, 2*i+1) if j not in span]
    trace = [f"obs{i}{field}" for i in span for field in ("x", "p", "l", "h")] if debug else []
    leaves = [f"tx{j}" for j in links if j >= limit]
    return inputs, links, trace, leaves


def source(span, limit, debug):
    inputs, links, trace, _ = ports(span, limit, debug)
    decl = ["clk: in Clock<D>", "rst: in Reset<D>", "boost: in Bit"]
    decl += [f"rx{i}: in UInt<13>" for i in inputs]
    decl += [f"tx{j}: out UInt<13>" for j in links]
    decl += [f"{name}: out UInt<13>" for name in trace]
    lines = ["use std.fixed.SFixed", "use dsp.fir3.FixedFir3",
             "cell FirTree<D: Domain>(" + ",\n    ".join(decl) + ") {"]
    # twos-complement raw Q2.6, including the negative outer taps.
    for name, lo, hi in (("pos", 16, 32), ("mid", 32, 64), ("neg", 240, 224)):
        lines += [
            f"    signal u{name}: UInt<8> := select priority {{ boost => {hi}, default => {lo}, }}",
            f"    signal c{name}: SFixed<8, 6> := SFixed<8, 6> {{ raw: as_sint(u{name}) }}",
        ]
    for i in span:
        src = f"rx{i}" if i in inputs else f"transport{i}"
        lines += [
            f"    signal x{i}: SFixed<12, 8> := SFixed<12, 8> {{ raw: as_sint(truncate<12>({src})) }}",
            f"    reg phase{i}: Bit reset(rst, 0)",
        ]
        for j, coeff in ((2*i, "cpos"), (2*i+1, "cneg")):
            lines += [
                f"    signal v{j}: Bit",
                f"    signal y{j}: SFixed<12, 8>",
                f"    place FixedFir3<D>(clk: clk, rst: rst, sample_valid: {src}[12],",
                f"        x: x{i}, c0: {coeff}, c1: cmid, c2: {coeff}, result_valid: v{j}, y: y{j})",
                f"    signal bits{j}: UInt<13> := zext<13>(as_uint(y{j}.raw))",
                f"    signal tagged{j}: UInt<13> := select priority {{ v{j} => bits{j} + 4096, default => bits{j}, }}",
                f"    signal sent{j}: UInt<13> := select priority {{",
                f"        v{j} and phase{i} and not rst => tagged{j}, default => 0, }}",
            ]
            if j in links:
                lines.append(f"    tx{j} := sent{j}")
            else:
                lines += [f"    reg transport{j}: UInt<13> reset(rst, 0)",
                          f"    next transport{j} := sent{j}"]
        lines += [f"    assert(v{2*i} eq v{2*i+1})",
                  f"    next phase{i} := phase{i} xor v{2*i}"]
        if debug:
            lines += [f"    obs{i}x := {src}",
                      f"    obs{i}p := select priority {{ phase{i} => 1, default => 0, }}",
                      f"    obs{i}l := tagged{2*i}", f"    obs{i}h := tagged{2*i+1}"]
    return "\n".join(lines + ["}", ""])


def generate(out, depth, n, debug):
    layout = spans(depth, n)
    limit = 1 << depth
    out.mkdir()
    for k, span in enumerate(layout):
        (out / f"part{k}.syl").write_text(source(span, limit, debug))
    inputs, links, trace, leaves = ports(range(1, limit), limit, debug)
    assert inputs == [1] and links == list(range(limit, 2*limit))
    cuts = sum(len(ports(s, limit, debug)[0]) for s in layout) - 1
    manifest = dict(depth=depth, debug=debug, owners=[list(s) for s in layout],
                    cut_edges=cuts, duplicated_coefficient_selects=3*(n-1),
                    leaf_ports=leaves, trace_ports=trace)
    (out / "layout.json").write_text(json.dumps(manifest, indent=2))
    return manifest


def driver(depth, debug):
    limit = 1 << depth
    observe = []
    for i in range(1, limit):
        if debug:
            for field in "xplh":
                observe.append(f"if (capture) raw.push_back(dut.obs{i}{field});")
        if 2*i >= limit:
            for j in (2*i, 2*i+1):
                observe.append(f"digest += uint64_t(dut.tx{j}) * (2 * (t * {limit} + {j-limit}) + 1);")
                observe.append(f"if (capture) raw.push_back(dut.tx{j});")
    width = limit + (4*(limit-1) if debug else 0)
    template = Path(__file__).with_name("driver.cpp").read_text()
    return template.replace("// OBSERVE", "\n        ".join(observe)).replace("FIR_WIDTH", str(width))
