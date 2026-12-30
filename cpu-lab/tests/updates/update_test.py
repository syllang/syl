"""Replay indexed updates in Syl, emitted RTL and a direct row specification."""

import argparse
from itertools import product
import json
import os
from pathlib import Path
from random import Random
import re
import shutil
import subprocess
import tempfile

LAB = Path(__file__).resolve().parents[2]
SYLC = os.getenv("SYLC", "sylc")
INPUTS = "old_rows en0 addr0 data0 mask0 en1 addr1 data1 mask1".split()
OUTPUTS = "new_rows conflict oob0 oob1".split()
SEED = 0xD15A


def run(command, cwd, stdin=None):
    result = subprocess.run(command, cwd=cwd, input=stdin, text=True, stdout=subprocess.PIPE)
    if result.returncode:
        raise RuntimeError((command, result.stdout[-1500:]))
    return result.stdout


def configurations(n, a, w, policy):
    return dict(N=n, A=a, W=w, POLICY=policy)


def compiler(params, *mode):
    args = [SYLC, *mode, "packages/updates", "--top", "IndexedUpdate"]
    for key, value in params.items():
        args.extend(("--param", f"{key}={value}"))
    return args


def invalid():
    for a, policy, reason in [(1, 0, "ADDR_W too small"), (2, 3, "requires POLICY")]:
        cmd = compiler(configurations(3, a, 2, policy), "sim", "--backend", "cpu-ref")
        p = subprocess.run(cmd, cwd=LAB, capture_output=True, text=True)
        if p.returncode == 0 or reason not in p.stderr:
            raise AssertionError((cmd, p.stderr))


def stimuli(n, a, w):
    rng = Random(SEED)
    widths = (n*w, 1, a, w, w, 1, a, w, w)

    def bits(size):
        return format(rng.getrandbits(size), f"0{size}b")

    if (n, a, w) == (3, 2, 2):
        # Cross every address, enable and mask, including disabled bad codes.
        for e, f, i, j, x, y in product(range(2), range(2), *([range(4)]*4)):
            yield [bits(n*w), str(e), f"{i:02b}", bits(w), f"{x:02b}",
                   str(f), f"{j:02b}", bits(w), f"{y:02b}"]
        # All four-state addresses, including partial mismatch, X and Z.
        addresses = ["".join(s) for s in product("01xz", repeat=a)]
        for i, j in product(addresses, repeat=2):
            yield ["1xx0zz", "1", i, "10", "10", "1", j, "01", "01"]
            yield ["x001z1", "1", i, "11", "11", "1", j, "00", "11"]
    for alphabet in ("01", "01xz"):
        for _ in range(128):
            yield ["".join(rng.choices(alphabet, k=k)) for k in widths]


def binary(values, n, w, policy):
    """Atomic writes by address, independent of hardware row decomposition."""
    old, e, i, x, mx, f, j, y, my = [int(value, 2) for value in values]
    valid0, valid1 = e and i < n, f and j < n
    same = valid0 and valid1 and i == j
    reject = same and (policy == 0 or (policy == 2 and mx & my))
    if not reject:
        for enabled, address, data, mask in (
            (valid0, i, x, mx), (valid1 and not (same and policy == 1), j, y, my)
        ):
            if enabled:
                shift = w*address
                old = (old & ~(mask << shift)) | ((data & mask) << shift)
    return [f"{old:0{n*w}b}", str(int(bool(reject))), str(int(e and i >= n)), str(int(f and j >= n))]


def compare(work, params):
    n, a, w, policy = params.values()
    samples = list(stimuli(n, a, w))
    (work / "stimulus_test.txt").write_text("".join(" ".join(s)+"\n" for s in samples))
    overrides = [f"-PCompare.{k}={v}" for k, v in params.items()]
    run(["iverilog", "-g2012", "-s", "Compare", *overrides, "-o", "test.vvp",
         "dut_test.sv", "row_test.sv"], work)
    rtl = run(["vvp", "test.vvp"], work).splitlines()
    requests = [dict(op="step", drive=dict(zip(INPUTS, s)), read=OUTPUTS) for s in samples]
    stream = "".join(json.dumps(req)+"\n" for req in requests)
    native = run(compiler(params, "sim", "--interactive"), LAB, stream).splitlines()
    if json.loads(native[0])["event"] != "ready":
        raise AssertionError(native[0])
    for step, (s, expect, reply) in enumerate(zip(samples, rtl, native[1:], strict=True)):
        result = json.loads(reply)
        if not result["ok"]:
            raise AssertionError(result)
        got = [result["values"][name] for name in OUTPUTS]
        if got != expect.split():
            raise AssertionError((params, step, s, got, expect))
        if set("".join(s)) <= {"0", "1"} and got != binary(s, n, w, policy):
            raise AssertionError((params, step, s, got, binary(s, n, w, policy)))
    return len(samples)


def proof_and_cost(work, params):
    args = " ".join(f"-set {k} {v}" for k, v in params.items())
    load = f"read_verilog -sv dut_test.sv row_test.sv; chparam {args} RowReference; "
    proof = ("hierarchy -check; proc; miter -equiv -flatten RowReference IndexedUpdate m; "
             "hierarchy -top m; sat -verify -prove trigger 0")
    run(["yosys", "-Q", "-p", load+proof], work)
    costs = []
    for top in ("RowReference", "IndexedUpdate"):
        script = f"synth -flatten -top {top} -lut 6; ltp -noff"
        log = run(["yosys", "-Q", "-p", load+script], work)
        if re.search(r"\d+\s+\$_.*(?:DFF|LATCH)", log):
            raise AssertionError("unexpected state")
        luts = re.findall(r"^\s*(\d+)\s+\$lut\s*$", log, re.M)[-1]
        depth = re.search(r"Longest topological path .*length=(\d+)", log)[1]
        costs.append(f"{luts}/{depth}")
    return " ".join(costs)


def clocked(work):
    source = ["tests/updates/clocked_test.syl", "--package-root", ".", "--top", "ClockedUpdateTest"]
    run([SYLC, *source, "--out", work/"clocked_test.sv"], LAB)
    check = ("read_verilog -sv clocked_test.sv; prep -flatten -top ClockedUpdateTest; "
             "select -assert-count 1 t:$dff")
    run(["yosys", "-Q", "-p", check], work)
    requests = []
    expected = []
    state = "000000"
    for cycle, sample in enumerate(stimuli(3, 2, 2)):
        if cycle >= 1024:
            break
        reset = cycle % 257 == 0
        drive = dict(zip(INPUTS[1:], sample[1:]), rst=str(int(reset)))
        requests.append(dict(op="step", drive=drive, clocks=["clk"], read=["rows"]))
        state = "000000" if reset else binary([state, *sample[1:]], 3, 2, 2)[0]
        expected.append(state)
    stream = "".join(json.dumps(req)+"\n" for req in requests)
    lines = run([SYLC, "sim", "--interactive", *source], LAB, stream).splitlines()
    for step, (value, line) in enumerate(zip(expected, lines[1:], strict=True)):
        result = json.loads(line)
        if not result["ok"] or result["values"]["rows"] != value:
            raise AssertionError((step, requests[step], value, result))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scale", action="store_true", help="also measure larger tables")
    args = parser.parse_args()
    invalid()
    sizes = [(1, 1, 1), (3, 2, 2), (5, 4, 8)]
    if args.scale:
        sizes += [(8, 3, 32), (16, 4, 32), (32, 5, 32), (64, 6, 32)]
    print("N A W policy vectors reference(LUT6/depth) candidate(LUT6/depth)")
    with tempfile.TemporaryDirectory() as d:
        work = Path(d)
        clocked(work)
        shutil.copyfile(Path(__file__).with_name("row_test.sv"), work/"row_test.sv")
        for size, policy in product(sizes, range(3)):
            params = configurations(*size, policy)
            run(compiler(params)+["--out", work/"dut_test.sv"], LAB)
            count = compare(work, params)
            print(*size, policy, count, proof_and_cost(work, params), flush=True)


if __name__ == "__main__":
    main()
