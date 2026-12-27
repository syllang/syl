#!/usr/bin/env python3
"""Check DmaEngine using Yosys SAT and ABC PDR. Set SYLC or ABC to override tools."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]


def prove(directory: Path, abc: str) -> None:
    # Falsify unreachability for both witness paths. Only those two queries
    # prescribe initial values and legal inputs. The PDR model has no such
    # constraints. Nondeterministic inputs represent any undefined bits.
    script = """
        read_verilog -sv engine.sv axi_dma_test.sv
        prep -flatten -top AxiDmaTest
        memory_map
        opt
        check -assert
        sat -seq 15 -set-init-zero -set legal 1 -set reset 0 -falsify -prove exercised 0
        sat -seq 8 -set-init-zero -set legal 1 -set reset 0 -falsify -prove exercised_error 0
        techmap
        opt
        dffunmap
        aigmap
        clean
        setundef -anyseq
        write_aiger -miter -zinit dma.aig
    """
    subprocess.run(
        ["yosys", "-Q", "-T", "-p", script], cwd=directory,
        stdout=subprocess.DEVNULL, check=True, timeout=180,
    )
    print("PASS DmaEngine stalled tail with W before AW and delayed B, plus R error drainage")
    # AIGER 1.9 counts normal outputs, AND gates, bad states and constraints.
    # Require one bad state, no ordinary outputs or assumptions.
    with (directory / "dma.aig").open("rb") as model:
        header = model.readline().split()
    if (
        header[:1] != [b"aig"] or header[4:5] != [b"0"]
        or header[6:7] != [b"1"] or any(int(v) for v in header[7:])
    ):
        raise RuntimeError(f"expected one safety property, got {header!r}")
    result = subprocess.run(
        [abc, "-s", "-q", "read_aiger dma.aig; strash; pdr"],
        cwd=directory, capture_output=True, check=True, timeout=180, text=True,
    )
    # A counterexample can also exit successfully.
    if not any(line.startswith("Property proved.") for line in result.stdout.splitlines()):
        raise RuntimeError(f"ABC did not prove DMA safety: {result.stdout}{result.stderr}")
    print("PASS DmaEngine unbounded AXI channel safety")


def main() -> None:
    names = [os.environ["ABC"]] if os.environ.get("ABC") else ["yosys-abc", "berkeley-abc", "abc"]
    abc = next((path for name in names if (path := shutil.which(name))), None)
    if not abc or not shutil.which("yosys"):
        raise SystemExit("required tools: Yosys and ABC (yosys-abc, berkeley-abc or abc)")
    compiler = [os.environ["SYLC"]] if os.environ.get("SYLC") else [
        "cargo", "run", "--locked", "--quiet", "-p", "sylc", "--",
    ]
    with tempfile.TemporaryDirectory() as work:
        directory = Path(work)
        subprocess.run(
            [*compiler, "emit", "--std-root", "examples/std", "--out", directory / "engine.sv",
             "examples/dma/engine.syl"],
            cwd=ROOT, check=True,
        )
        shutil.copyfile(Path(__file__).with_suffix(".sv"), directory / "axi_dma_test.sv")
        prove(directory, str(Path(abc).absolute()))


if __name__ == "__main__":
    main()
