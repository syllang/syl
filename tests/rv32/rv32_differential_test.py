#!/usr/bin/env python3
"""Compare every RV32IM writeback and data transfer against a sequential ISA model."""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

sys.dont_write_bytecode = True
from driver_test import Driver, Simulation
from programs_test import Coverage, Program, directed, random_program

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DEMO = ROOT / "examples" / "rv32"
SEEDS = (0x53594C, 0x12345678, 0xDEADBEEF)


def build(work: Path, soc: bool) -> Path:
    name, top = ("soc", "Rv32Soc") if soc else ("core", "Rv32Core")
    rtl, obj = work / f"{name}.sv", work / name
    compiler = [os.environ["SYLC"]] if os.getenv("SYLC") else ["cargo", "run", "-q", "-p", "sylc", "--"]
    subprocess.run([*compiler, "--std-root", "examples/std", "--out", rtl, DEMO / f"{name}.syl"],
                   cwd=ROOT, check=True)
    flags = "-std=c++17 -fPIC" + (" -DTEST_SOC" if soc else "")
    result = subprocess.run(
        [
            "verilator", "--cc", "--exe", "--build", "-j", "2", "--sv", "--assert", "--trace",
            "--top-module", top, "--Mdir", obj, "-CFLAGS", flags, "-LDFLAGS", "-shared",
            "-o", "bridge.so", rtl, HERE / "bridge_test.cpp",
        ],
        cwd=work, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    if result.returncode:
        raise RuntimeError(result.stdout)
    return obj / "bridge.so"


def check(lib: Path, program: Program, image: bytes, seed: int, stalls: bool,
          options: argparse.Namespace, coverage: Coverage | None = None) -> Counter[str]:
    schedule = "random" if stalls else "eager"
    tag = f"{program.name}-{schedule}-{seed:08x}"
    trace = options.waves / f"{tag}.vcd" if options.waves else None
    if trace:
        trace.with_suffix(".bin").write_bytes(image)
        if program.source:
            trace.with_suffix(".s").write_text(program.source + "\n")
    sim = Simulation(lib, trace)
    driver = Driver(sim, program, image, seed, stalls, coverage)
    try:
        stats = driver.run()
    except AssertionError as error:
        replay = f"python3 tests/rv32/{Path(__file__).name} --case {program.name}"
        if program.name != "firmware":
            replay += f" --seed {seed:#x} --schedule {schedule} --length {options.length}"
        history = "\n".join(driver.history)
        raise RuntimeError(
            f"{tag} cycle {driver.stats['cycles']}, after {driver.stats['retirements']} "
            f"retirements\n{history}\n{error}\nReplay with {replay} --waves NEW_DIRECTORY"
        ) from error
    finally:
        sim.close()
    if trace and not trace.stat().st_size:
        raise RuntimeError(f"empty waveform {trace}")
    return stats


def core_suite(work: Path, cases: list[Program], options: argparse.Namespace) -> None:
    lib = build(work, False)
    totals: Counter[str] = Counter()
    coverage = Coverage()
    seeds = tuple(dict.fromkeys(options.seed or SEEDS))
    selected = [(case, seeds[0]) for case in cases
                if options.case in ("all", "core", case.name)]
    if options.case in ("all", "core", "random"):
        selected += [(random_program(seed, options.length), seed) for seed in seeds]
    else:
        seeds = seeds[:1]
    schedules = {"both": [False, True], "eager": [False], "random": [True]}
    for case, seed in selected:
        image = case.assemble(work)
        for stalls in schedules[options.schedule]:
            totals.update(check(lib, case, image, seed, stalls, options, coverage))
    if options.case in ("all", "core"):
        coverage.check()
    if not selected or not totals["retirements"]:
        raise RuntimeError("no core comparisons ran")
    print(f"PASS Rv32Core {len(selected)} programs, schedule={options.schedule}, "
          f"seeds={','.join(hex(seed) for seed in seeds)}, {dict(totals)}", flush=True)


def soc_suite(work: Path, options: argparse.Namespace) -> None:
    boot = work / "boot"
    subprocess.run([sys.executable, DEMO / "firmware" / "build.py", boot], check=True)
    words = (boot / "firmware.hex").read_text().split()
    if len(words) != 1024:
        raise ValueError(f"expected 1024 boot words, got {len(words)}")
    image = b"".join(int(word, 16).to_bytes(4, "little") for word in words)
    lib = build(work, True)
    previous = Path.cwd()
    try:
        os.chdir(boot)  # The RTL loads firmware.hex relative to the simulation process.
        stats = check(lib, Program("firmware", ""), image, 0, False, options)
    finally:
        os.chdir(previous)
    print(f"PASS Rv32Soc firmware {dict(stats)}", flush=True)


def main() -> None:
    cases = directed()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", default="all",
                        choices=["all", "core", "firmware", "random", *(c.name for c in cases)])
    parser.add_argument("--schedule", default="both", choices=["both", "eager", "random"],
                        help="core bus readiness, in addition to directed stalls")
    parser.add_argument("--seed", type=lambda n: int(n, 0), action="append",
                        help="32-bit stall and program seed, repeat for additional random programs")
    parser.add_argument("--length", type=int, default=1024, help="random operations before EBREAK")
    parser.add_argument("--waves", type=Path, help="new directory for VCDs and replay images")
    options = parser.parse_args()
    if options.length < 1 or any(n < 0 or n > 0xFFFF_FFFF for n in options.seed or ()):
        parser.error("length must be positive and seeds must fit in an unsigned 32-bit number")
    tools = ["clang", "ld.lld", "verilator"]
    if options.case in ("all", "firmware"):
        tools.append("llvm-objcopy")
    for tool in tools:
        if not shutil.which(tool):
            parser.error(f"{tool} is required on PATH")
    if options.waves:
        options.waves = options.waves.absolute()
        options.waves.mkdir(parents=True, exist_ok=False)
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="rv32-") as tmp:
        work = Path(tmp).resolve()
        if options.case != "firmware":
            core_suite(work, cases, options)
        if options.case in ("all", "firmware"):
            soc_suite(work, options)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, AssertionError, subprocess.CalledProcessError) as error:
        sys.exit(f"RV32IM differential test failed: {error}")
