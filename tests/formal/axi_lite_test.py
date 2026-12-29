#!/usr/bin/env python3
"""Prove AxiLiteTarget with Yosys and ABC PDR. Set SYLC or ABC to override the tools."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]


def prove(directory: Path, abc: str, addr: int, data: int) -> None:
    # First check that simultaneous retirement is reachable from reset.
    # Only the witness search uses -set-init-zero. AIGER preserves arbitrary
    # initial register values, with the scoreboard forcing the first reset.
    script = f"""
        read_verilog -sv axi.sv axi_lite_test.sv
        chparam -set AW {addr} -set DW {data} AxiLiteTest
        prep -flatten -top AxiLiteTest
        check -assert
        sat -falsify -prove exercised 0 -seq 9 -set-init-zero
        techmap
        opt
        dffunmap
        aigmap
        clean
        write_aiger -miter -zinit safety{data}.aig
    """
    subprocess.run(
        ["yosys", "-Q", "-T", "-p", script], cwd=directory,
        stdout=subprocess.DEVNULL, check=True, timeout=90,
    )
    # ABC may exit successfully after finding a counterexample. Require an
    # explicit proof of our single bad-state output, with no constraints.
    with (directory / f"safety{data}.aig").open("rb") as model:
        header = model.readline().split()
    if (
        header[:1] != [b"aig"] or header[4:5] != [b"0"]
        or header[6:7] != [b"1"] or any(int(v) for v in header[7:])
    ):
        raise RuntimeError(f"expected one safety property, got {header!r}")
    result = subprocess.run(
        [abc, "-s", "-q", f"read_aiger safety{data}.aig; strash; pdr"],
        cwd=directory, capture_output=True, check=True, timeout=90, text=True,
    )
    if not any(line.startswith("Property proved.") for line in result.stdout.splitlines()):
        raise RuntimeError(f"ABC did not prove AXI{data}: {result.stdout}{result.stderr}")
    print(f"PASS AxiLiteTarget ADDR_W={addr} DATA_W={data} reachability and unbounded safety")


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
            [*compiler, "emit", "--std-root", "examples/std", "--out", directory / "axi.sv",
             "examples/std/axi.syl"],
            cwd=ROOT, check=True,
        )
        shutil.copyfile(Path(__file__).with_suffix(".sv"), directory / "axi_lite_test.sv")
        for addr, data in [(8, 32), (17, 64)]:
            prove(directory, str(Path(abc).absolute()), addr, data)


if __name__ == "__main__":
    main()
