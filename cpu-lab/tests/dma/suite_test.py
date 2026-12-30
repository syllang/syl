"""Parameter sweep, boundary checks and source-level DMA fault injection."""

import argparse
from itertools import product
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from dma_test import DMA, readback
from model_test import Transcript

TEST = Path(__file__).with_name("dma_test.py")
MUTANTS = {
    "short-read": ("UInt<8>(L) - 1", "UInt<8>(L) - 2", "rsp_ready"),
    "cross-return": ("rsp_id eq UInt<8>(I)", "rsp_id eq UInt<8>(0)", "rsp_ready"),
    "bad-copy": ("writing => buffer,", "writing => buffer xor 1,", "req_data"),
    "changed-grant": ("held != 0 => held,", "held != 0 => winner,", "req_addr"),
    "unknown": ("req_valid := grant != 0", "req_valid := not z<Bit>()", "req_valid"),
    "skip-word": ("target + 4", "target + 8", "req_addr"),
}


def mapped_replay(sy, out, policy, latency):
    # Lower each mapped LUT to combinational logic before writing Verilog.
    # A variable-shift LUT model in Icarus propagates even irrelevant X
    # inputs across synchronous reset. Never coerce X samples to zero.
    case = out / f"n2-{policy}-l{latency}"
    report = subprocess.check_output([sy, "synth", DMA, "--top", "DmaFabric", "--param", "N=2",
                    "--param", f"RR={str(policy == 'rr').lower()}", "--param", f"L={latency}",
                    "--out-dir", case / "synth"], text=True)
    (case / "synth.log").write_text(report)
    subprocess.run(["yosys", "-q", "-p", "read_json synth/netlist.json; "
                    "techmap; write_verilog -noattr gates.v"], cwd=case, check=True)
    subprocess.run(["iverilog", "-g2012", "-s", "test", "-o", "gates", "gates.v", "dma_test.sv"],
                   cwd=case, check=True)
    samples = subprocess.check_output(["vvp", "gates"], cwd=case, text=True, timeout=60)
    (case / "gates.log").write_text(samples)
    readback(samples, Transcript(2, policy, latency, 20261230).generate())
    print(policy, latency, "mapped replay matched", flush=True)


def suite(out):
    sy = os.environ.get("SYLC", "sylc")
    for n, policy, latency in product((1, 2, 3), ("rr", "fixed"), (1, 3)):
        case = out / f"n{n}-{policy}-l{latency}"
        subprocess.run([sys.executable, "-B", TEST, "--channels", str(n), "--policy", policy,
                        "--latency", str(latency), "--out", case], check=True)

    mapped_replay(sy, out, "rr", 1)
    mapped_replay(sy, out, "fixed", 3)

    # compile_error is enforced during native elaboration. A matching syntax
    # error, missing executable, or an arbitrary crash cannot satisfy this gate.
    for param, message in [
        ("N=0", "dimension N = 0"), ("N=256", "DmaFabric requires"),
        ("L=0", "DmaClient requires"), ("L=256", "DmaClient requires"),
    ]:
        result = subprocess.run([sy, "sim", DMA, "--top", "DmaFabric", "--param", param],
                                capture_output=True, text=True, timeout=30)
        (out / f"{param}.log").write_text(result.stderr)
        if result.returncode == 0 or message not in result.stderr:
            raise AssertionError(f"{param} unexpected result {result.stderr}")
        print(param, "rejected", flush=True)

    # Both monitors must detect the mutation at the same signal and edge.
    case = out / "n2-fixed-l3"
    for name, (old, new, signal) in MUTANTS.items():
        root = out / name
        root.mkdir(exist_ok=True)
        source = DMA.read_text()
        if source.count(old) != 1:
            raise AssertionError(f"{name}: update source mutation site")
        path = root / "mutant.syl"
        path.write_text(source.replace(old, new))
        flags = [path, "--top", "DmaFabric", "--param", "N=2", "--param", "RR=false",
                 "--param", "L=3"]
        result = subprocess.run([sy, "sim", *flags, "--backend", "cpu-ref",
                                 "--stimulus", case / "stimulus.json"],
                                capture_output=True, text=True, timeout=60)
        (root / "native.log").write_text(result.stderr)
        failure = re.search(r"step (\d+), DmaFabric\.(\w+): expected", result.stderr)
        if result.returncode == 0 or not failure or failure[2] != signal:
            raise AssertionError(f"{name} expected divergence at {signal}, got {result.stderr}")
        subprocess.run([sy, "emit", *flags, "--out", root / "mutant.sv"], check=True)
        binary = root / "mutated"
        subprocess.run(["iverilog", "-g2012", "-s", "test", "-o", binary, root / "mutant.sv",
                        case / "dma_test.sv"], check=True)
        rtl = subprocess.check_output(["vvp", binary], cwd=case, text=True, timeout=60)
        (root / "rtl.log").write_text(rtl)
        try:
            readback(rtl, Transcript(2, "fixed", 3, 20261230).generate())
        except AssertionError as caught:
            match = re.fullmatch(r"cycle (\d+) (pre|post) (\w+): .*", str(caught))
            if not match or match[3] != signal or (
                    int(match[1]) * 2 + (match[2] == "post") != int(failure[1])):
                raise AssertionError(f"{name}: {failure[0]} disagrees with RTL {caught}") from caught
            print(name, "caught", str(caught), flush=True)
        else:
            raise AssertionError(f"{name} escaped RTL monitor")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        suite((args.out or Path(tmp)).resolve())
