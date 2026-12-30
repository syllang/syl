"""Check sustained retirement on the eight-word Parallax store loop."""
import argparse
import os
from pathlib import Path
import subprocess as sp

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    for lq, sq in [(8, 8), (32, 16)]:
        work = args.out.resolve() / f"{lq}-{sq}"
        work.mkdir(parents=True, exist_ok=True)
        print("LQ", lq, "SQ", sq, flush=True)
        sp.run([os.environ.get("SYLC", "sylc"), "cores/parallax", "cores/lsu",
                "packages/mul/killable_mul_lo.syl", "--top", "Parallax", "--param",
                f"LQ={lq}", "--param", f"SQ={sq}", "--out", work / "dut.sv"],
               cwd=LAB, check=True)
        sp.run(["iverilog", "-g2012", "-s", "loop_test", "-o", "sim", "dut.sv",
                HERE / "loop_test.sv"], cwd=work, check=True)
        for latency in [1, 19]:
            for n in [4, 5]:
                sp.run(["vvp", "sim", f"+n={n}", f"+latency={latency}"],
                       cwd=work, check=True, timeout=60)


if __name__ == "__main__":
    main()
