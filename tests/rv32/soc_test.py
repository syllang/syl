#!/usr/bin/env python3
"""Build RV32IM firmware, exercise the Syl SoC and synthesize its pin-level top."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BUILD = ROOT / "examples/rv32/firmware/build.py"
STD = ROOT / "examples/std"


def run(*args, cwd=ROOT):
    subprocess.run(args, cwd=cwd, check=True)


def reject(message, *args, cwd=ROOT):
    result = subprocess.run(args, cwd=cwd, capture_output=True, text=True)
    if not result.returncode or message not in result.stderr:
        raise RuntimeError(f"expected rejection containing {message!r}: {result.stderr}")


def firmware(work):
    demo = work / "demo"
    repeat = work / "repeat"
    for destination in (demo, repeat):
        run(sys.executable, BUILD, destination)
    for name in ("firmware.hex", "firmware.elf"):
        if (demo / name).read_bytes() != (repeat / name).read_bytes():
            raise RuntimeError(f"non-reproducible {name}")
    for case in ("fault", "exit"):
        run(sys.executable, BUILD, work / case, "--source", HERE / f"{case}_test.c")

    # Check the linker's ROM and stack limits rather than truncating an image.
    for region, decl, error in (
        ("rom", "const volatile int x[1024] = {1}", "ROM"),
        ("ram", "volatile int x[1024]", "reserve 1 KiB for the stack"),
    ):
        source = work / f"{region}_overflow_test.c"
        source.write_text(decl + ";\nint main(void) { return x[0]; }\n", encoding="ascii")
        reject(error, sys.executable, BUILD, work / region, "--source", source)
    print("PASS deterministic firmware and linker limits", flush=True)


def verilator(work):
    demo = work / "demo"
    run("verilator", "--lint-only", "--sv", "--top-module", "Rv32Pins", "soc.sv", cwd=demo)
    for top, bench, params, flags in (
        ("Rv32Bus", "bus", ["-GCLKS_PER_BIT=3"], "-DTEST_CLKS_PER_BIT=3"),
        ("Rv32Soc", "soc", [], ""),
    ):
        obj = work / bench
        run("verilator", "--cc", "--exe", "--build", "-j", "2", "--sv",
            "--top-module", top, "--Mdir", obj, *params, "-CFLAGS", f"-std=c++17 {flags}",
            "soc.sv", HERE / f"{bench}_test.cpp", "-o", "sim", cwd=demo)
        run(obj / "sim", cwd=demo)
    run(work / "soc/sim", "--fault", cwd=work / "fault")


def pins(work):
    demo = work / "demo"
    run("iverilog", "-g2012", "-s", "Rv32PinsTest", "-o", "pins_sim",
        "soc.sv", HERE / "pins_test.sv", cwd=demo)
    for case, passed, gpio in (("demo", 1, "54"), ("fault", 0, "a1"), ("exit", 0, "b2")):
        run("vvp", demo / "pins_sim", f"+pass={passed}", f"+gpio={gpio}", cwd=work / case)
    run("yosys", "-Q", "-q", "-p",
        "read_verilog -sv soc.sv; hierarchy -check -top Rv32Pins; proc; "
        "select -assert-none t:$dlatch t:$adlatch t:$dlatchsr; "
        "synth_ecp5 -top Rv32Pins; check -assert; select -assert-min 2 t:DP16KD", cwd=demo)
    print("PASS Rv32Pins ECP5 synthesis with block RAM", flush=True)


def native_boot(compiler, demo):
    steps = [{"drive": {"rst": 1}, "clocks": ["clk"],
              "expect": {"halted": 0, "tx": 1, "exit_valid": 0}}]
    steps += [{"drive": {"rst": 0}, "clocks": ["clk"]}] * 10000
    steps.append({"expect": {"halted": 1, "tx": 1, "gpio": 0x54, "exit_valid": 1, "exit_code": 0}})
    (demo / "boot_test.json").write_text(json.dumps(steps), encoding="ascii")
    run(*compiler, "sim", "--std-root", STD, "--package-root", ROOT, ROOT / "examples/rv32/soc.syl",
        "--top", "Rv32Soc", "--fail-on-x", "--stimulus", "boot_test.json", cwd=demo)
    print("PASS Rv32Soc native four-state boot", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", action="store_true", help="also boot in Syl's four-state simulator")
    args = parser.parse_args()
    for tool in ("clang", "ld.lld", "llvm-objcopy", "verilator", "iverilog", "vvp", "yosys"):
        if not shutil.which(tool):
            parser.error(f"{tool} is required on PATH")
    if os.environ.get("SYLC"):
        path = shutil.which(os.environ["SYLC"])
        if not path:
            parser.error("SYLC must name an executable")
        compiler = [Path(path).resolve()]
    else:
        compiler = ["cargo", "run", "--quiet", "--manifest-path", ROOT / "Cargo.toml", "-p", "sylc", "--"]

    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as directory:
        work = Path(directory)
        demo = work / "demo"
        firmware(work)
        run(*compiler, "--std-root", STD, "--out", demo / "soc.sv", "examples/rv32/soc_pins.syl")
        reject("UartTx requires 1 <= CLOCKS_PER_BIT <= 65536", *compiler, "sim",
               "--std-root", STD, "--package-root", ROOT, ROOT / "examples/rv32/soc_bus.syl",
               "--top", "Rv32Bus", "--param", "CLKS_PER_BIT=0", "--cycles", "0", cwd=demo)
        verilator(work)
        pins(work)
        if args.native:
            native_boot(compiler, demo)


if __name__ == "__main__":
    main()
