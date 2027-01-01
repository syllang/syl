"""Check native state transitions and the synthesized register file shape."""

import json
import os
from pathlib import Path
import subprocess
import tempfile

LAB = Path(__file__).resolve().parents[2]
SYLC = os.getenv("SYLC", "sylc")
TOP = ["--package-root", ".", "--top", "FpUnit", "--param", "X=64",
       "--param", "D=true", "cores/fp/unit.syl"]


def run(*args):
    subprocess.run(args, cwd=LAB, check=True)


def test_structure(tmp):
    rtl = tmp / "unit.sv"
    net = tmp / "net.json"
    run(SYLC, *TOP, "--out", rtl)
    run("yosys", "-q", "-p", f'read_verilog -sv "{rtl}"; hierarchy -check -top FpUnit; '
        f'proc; flatten; opt; memory_collect; check -assert; write_json "{net}"')
    cells = json.loads(net.read_text())["modules"]["FpUnit"]["cells"].values()
    memories = [c["parameters"] for c in cells if c["type"] == "$mem_v2"]
    shape = [[int(ram[key], 2) for key in ("SIZE", "WIDTH", "RD_PORTS", "WR_PORTS")]
             for ram in memories]
    if shape != [[32, 64, 3, 1]]:
        raise AssertionError(shape)
    print("PASS Yosys FPR 32 x 64, 3 reads, 1 write")


def test_native(tmp):
    steps = []

    def cycle(insn, value=0, commit=0, rst=0, **expect):
        steps.append(dict(drive=dict(rst=rst, insn=insn, xdata=0, load_data=value,
                                     frm=0, commit=commit), clocks=["clk"], expect=expect))

    cycle(0, rst=1)
    cycle(0x3007, 0x3ff0000000000000, 1)  # fld f0, 0(x0)
    cycle(0x3087, 0x4008000000000000, 1)  # fld f1, 0(x0)
    cycle(0x1a100153, flags=1, fp_data=0x3fd5555555555555)  # fdiv.d f2, f0, f1
    cycle(0x5a008153, flags=1, fp_data=0x3ffbb67ae8584caa)  # fsqrt.d f2, f1
    cycle(0x0a100153, flags=0, fp_data=0xc000000000000000)  # fsub.d f2, f0, f1
    cycle(0x2027, store_data=0)  # fsw f0, 0(x0)
    cycle(0x3027, store_data=0x3ff0000000000000)
    stimulus = tmp / "test_native.json"
    stimulus.write_text(json.dumps(steps))
    run(SYLC, "sim", *TOP, "--stimulus", stimulus)
    print("PASS native FpUnit")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        test_structure(Path(directory))
        test_native(Path(directory))
