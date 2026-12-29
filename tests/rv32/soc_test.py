#!/usr/bin/env python3
"""Build RV32IM firmware, exercise the Syl SoC and synthesize its pin-level top."""

import argparse
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BUILD = ROOT / "examples/rv32/firmware/build.py"
STD = ROOT / "examples/std"
PIN_CASES = {
    "demo": (1, "54"),
    "fault": (0, "a1"),
    "exit": (0, "b2"),
    "duplicate_exit": (0, "c3"),
}


def run(*args, cwd=ROOT):
    subprocess.run(args, cwd=cwd, check=True)


def reject(message, *args, cwd=ROOT):
    result = subprocess.run(args, cwd=cwd, check=False, capture_output=True, text=True)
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
    for case in PIN_CASES:
        if case != "demo":
            run(sys.executable, BUILD, work / case, "--source", HERE / f"{case}_test.c")

    # The linker must reject ROM overflow and leave room for the stack.
    for region, decl, error in (
        ("rom", "const volatile int x[1024] = {1}", "ROM"),
        ("ram", "volatile int x[1024]", "reserve 1 KiB for the stack"),
    ):
        source = work / f"{region}_overflow_test.c"
        source.write_text(decl + ";\nint main(void) { return x[0]; }\n", encoding="ascii")
        reject(error, sys.executable, BUILD, work / region, "--source", source)
        if (work / region).exists():
            raise RuntimeError(f"published an invalid {region} image")
    print("PASS deterministic firmware and linker limits", flush=True)


def verilator(work):
    demo = work / "demo"
    rtl = (demo / "soc.sv").read_text(encoding="utf-8")
    pins = rtl.partition("module Rv32Pins")[2].partition("endmodule")[0]
    for probe in ("d_valid", "d_addr", "d_wdata", "d_wstrb", "d_ready", "d_rdata", "d_fault",
                  "retire_valid", "retire_pc", "retire_insn", "retire_rd", "retire_data"):
        if pins.count(f".{probe}()") != 1:
            raise RuntimeError(f"expected one explicit open connection for Rv32Soc.{probe}")
    run("verilator", "-j", "2", "--lint-only", "--sv", "--top-module", "Rv32Pins", "soc.sv", cwd=demo)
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


def simulate_pins(executable, directory, passed, gpio, *, capture=False):
    # Icarus may report a runtime $error and still exit successfully.
    args = ["vvp", executable, f"+pass={passed}", f"+gpio={gpio}"]
    if capture:
        args.append("+capture")
    result = subprocess.run(args, cwd=directory, check=False, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout, end="", flush=True)
    if (result.returncode or "PASS Rv32Pins" not in result.stdout
            or "ERROR:" in result.stdout or "FATAL:" in result.stdout):
        raise RuntimeError(f"pin checks failed for {directory.name}")


def pins(work):
    demo = work / "demo"
    run("iverilog", "-g2012", "-s", "Rv32PinsTest", "-o", "pins_sim",
        "soc.sv", HERE / "pins_test.sv", cwd=demo)
    for case, (passed, gpio) in PIN_CASES.items():
        simulate_pins(demo / "pins_sim", work / case, passed, gpio)

    # Replay the optimized, technology-independent netlist. The ECP5 RAM
    # primitives in Yosys are black boxes, so check mapping separately.
    # Use the same 12 MHz, 115200 baud approximation for both netlists.
    setup = ("read_verilog -sv soc.sv; chparam -set CLKS_PER_BIT 104 Rv32Pins; "
             "hierarchy -check -top Rv32Pins; proc; "
             "select -assert-none t:$dlatch t:$adlatch t:$dlatchsr; ")
    run("yosys", "-Q", "-q", "-p", setup + "flatten; opt; memory -nomap; opt; "
        "check -assert; write_verilog -noattr lowered.v", cwd=demo)
    run("iverilog", "-g2012", "-DYOSYS_NETLIST", "-s", "Rv32PinsTest", "-o", "lowered_sim",
        "lowered.v", HERE / "pins_test.sv", cwd=demo)
    simulate_pins(demo / "lowered_sim", demo, 1, "54", capture=True)
    if (demo / "lowered-uart.bin").read_bytes() != b"Syl RV32IM 00587354\n":
        raise RuntimeError("unexpected bytes sampled on the lowered TX pin")
    run("yosys", "-Q", "-q", "-p", setup + "synth_ecp5 -top Rv32Pins -json mapped.json; check -assert; "
        "select -assert-min 2 t:DP16KD; tee -o stats.json stat -json", cwd=demo)
    stats = json.loads((demo / "stats.json").read_text(encoding="utf-8"))
    cells = stats["design"]["num_cells_by_type"]
    print(f"PASS Rv32Pins ECP5 synthesis LUT4={cells['LUT4']} DP16KD={cells['DP16KD']} "
          f"TRELLIS_FF={cells['TRELLIS_FF']}", flush=True)


def route(demo):
    # These are package sites for a timing experiment. There is no board
    # pinout, external delay constraint, or programming step.
    run("nextpnr-ecp5", "--quiet", "--Werror", "--25k", "--package", "CABGA381", "--speed", "6",
        "--freq", "12", "--seed", "1", "--threads", "1", "--json", "mapped.json",
        "--lpf", HERE / "ecp5_test.lpf", "--report", "route.json", "--textcfg", "route.config",
        cwd=demo)
    report = json.loads((demo / "route.json").read_text(encoding="utf-8"))
    if not (demo / "route.config").stat().st_size or not report["critical_paths"]:
        raise RuntimeError("missing routed configuration or timing paths")
    usage = report["utilization"]
    if usage["TRELLIS_IO"]["used"] != 13 or usage["DP16KD"]["used"] < 2:
        raise RuntimeError("expected 13 package pins and block RAM")
    clocks = report["fmax"]
    if len(clocks) != 1:
        raise RuntimeError(f"expected one routed clock, got {clocks}")
    timing = next(iter(clocks.values()))
    estimate = timing["achieved"]
    if timing["constraint"] != 12 or not math.isfinite(estimate) or estimate < 12:
        raise RuntimeError(f"12 MHz internal clock timing check failed: {timing}")
    print(f"PASS LFE5U-25F-6CABGA381 routed clock estimate {estimate:.2f} MHz, target 12 MHz",
          flush=True)


def native_boot(compiler, demo):
    steps = [{"drive": {"rst": 1}, "clocks": ["clk"],
              "expect": {"halted": 0, "tx": 1, "exit_valid": 0}}]
    steps += [{"drive": {"rst": 0}, "clocks": ["clk"]}] * 10000
    steps.append({"expect": {"halted": 1, "tx": 1, "gpio": 0x54, "exit_valid": 1, "exit_code": 0}})
    (demo / "boot_test.json").write_text(json.dumps(steps), encoding="ascii")
    run(*compiler, "sim", "--std-root", STD, "--package-root", ROOT, ROOT / "examples/rv32/soc.syl",
        "--top", "Rv32Soc", "--fail-on-x", "--stimulus", "boot_test.json", cwd=demo)
    print("PASS Rv32Soc native four-state boot", flush=True)


def resource_delivery(compiler, work):
    """Bind the demo once and deliver it from directories with different ROMs."""
    demo, alternate = work / "demo", work / "exit"

    def sha(path):
        return hashlib.sha256(path.read_bytes()).hexdigest()

    digest = sha(demo / "firmware.hex")
    other = sha(alternate / "firmware.hex")
    if digest == other:
        raise RuntimeError("expected different programs in the two working directories")
    manifest = work / "syl.toml"
    manifest.write_text(
        'schema_version = 1\n[resources."firmware.hex"]\n'
        f'path = "demo/firmware.hex"\nsha256 = "{digest}"\n', encoding="ascii"
    )
    project = ["--manifest", manifest, "--package-root", ROOT, "--std-root", STD,
               ROOT / "examples/rv32/soc.syl"]
    saved = work / "soc.json"
    run(*compiler, "instance", *project, "--top", "Rv32Soc", "--out", saved, cwd=demo)
    recorded = json.loads(saved.read_bytes())["resources"]
    if recorded != [{"declared": "firmware.hex", "source": "manifest",
                     "path": "demo/firmware.hex", "sha256": digest}]:
        raise RuntimeError(f"unexpected firmware selection {recorded}")

    def deliver(cwd):
        out = cwd / "delivery"
        run(*compiler, "build", *project, "--instance", saved, "--out-dir", out, cwd=cwd)
        images = json.loads((out / "report.json").read_bytes())["memory_images"]
        if images != [{"file": "firmware.hex", "sha256": digest}] or sha(out / "firmware.hex") != digest:
            raise RuntimeError(f"wrong packaged image in {out}: {images}")
        return {p.relative_to(out): sha(p) for p in out.rglob("*") if p.is_file()}

    if deliver(demo) != deliver(alternate):
        raise RuntimeError("the same instance produced different bundles across directories")
    run(*compiler, "sim", *project, "--instance", saved, "--fail-on-x",
        "--stimulus", demo / "boot_test.json", cwd=alternate)
    print("PASS identical Rv32Soc bundles and pinned demo boot from the exit firmware directory",
          flush=True)

    bus = ROOT / "examples/rv32/soc_bus.syl"
    declaration = next(i for i, line in enumerate(bus.read_text().splitlines(), 1)
                       if '@mem_init_file("firmware.hex")' in line)
    for command in ("sim", "build"):
        for name in ("firmware.hex", "absent.hex"):
            result = subprocess.run(
                [*compiler, command, *project, "--instance", saved,
                 "--resource", f"firmware.hex={name}", "--diagnostics-format=json"],
                cwd=alternate, capture_output=True,
            )
            if result.returncode != 1 or result.stdout or (alternate / "build").exists():
                raise RuntimeError(f"{command} did not stop before consuming {name}")
            error = json.loads(result.stderr)["diagnostics"][0]
            loc = error["location"]
            expected = [str(alternate / name)]
            if name == "firmware.hex":
                expected.extend([digest, other])
            if (error["code"] != "E_RESOURCE" or Path(loc["file"]).resolve() != bus
                    or loc["start_line"] != declaration
                    or any(token not in error["message"] for token in expected)):
                raise RuntimeError(f"incorrect diagnostic for {name}: {error}")
    print("PASS missing and substituted Rv32Soc images refused at their source attribute", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", action="store_true", help="also boot in Syl's four-state simulator")
    parser.add_argument("--route", action="store_true",
                        help="check package-only timing with nextpnr-ecp5 at 12 MHz")
    parser.add_argument("--artifacts", type=Path, metavar="NEW_DIR",
                        help="retain firmware, simulated UART and routing files with --native --route")
    args = parser.parse_args()
    if args.artifacts is not None:
        if not (args.route and args.native):
            parser.error("--artifacts requires --native --route")
        if args.artifacts.exists() or args.artifacts.is_symlink():
            parser.error(f"output already exists: {args.artifacts}")
    if args.route and not shutil.which("nextpnr-ecp5"):
        parser.error("--route requires nextpnr-ecp5 on PATH")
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
        if args.route:
            route(demo)
        if args.native:
            native_boot(compiler, demo)
            resource_delivery(compiler, work)
        if args.artifacts is not None:
            args.artifacts.mkdir(parents=True, exist_ok=False)
            for name in ("firmware.hex", "firmware.elf", "soc.sv", "lowered.v", "lowered-uart.bin",
                         "mapped.json", "stats.json", "route.json", "route.config", "boot_test.json"):
                shutil.copyfile(demo / name, args.artifacts / name)
            shutil.copyfile(HERE / "ecp5_test.lpf", args.artifacts / "ecp5_test.lpf")


if __name__ == "__main__":
    main()
