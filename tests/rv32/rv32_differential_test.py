#!/usr/bin/env python3
"""Compare every RV32IM writeback and data transfer against a sequential ISA model."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

sys.dont_write_bytecode = True
from driver_test import Driver, Simulation
from programs_test import FIRMWARE, Coverage, Program, directed, random_program

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DEMO = ROOT / "examples" / "rv32"
SEEDS = (0x53594C, 0x12345678, 0xDEADBEEF)


def compiler() -> list[str]:
    if path := os.getenv("SYLC"):
        return [str(ROOT / path) if os.path.dirname(path) else path]
    return ["cargo", "run", "-q", "--manifest-path", str(ROOT / "Cargo.toml"), "-p", "sylc", "--"]


def build(work: Path, soc: bool) -> Path:
    name, top = ("soc", "Rv32Soc") if soc else ("core", "Rv32Core")
    rtl, obj = work / f"{name}.sv", work / name
    subprocess.run([*compiler(), "--std-root", "examples/std", "--out", rtl, DEMO / f"{name}.syl"],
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


def replay_native(steps: list[dict[str, object]], soc: bool, path: Path, trace: Path | None,
                  replay: str) -> None:
    name, top = ("soc", "Rv32Soc") if soc else ("core", "Rv32Core")
    path.write_text(json.dumps(steps, separators=(",", ":")), encoding="ascii")
    command: list[str | Path] = [
        *compiler(), "sim", "--std-root", ROOT / "examples/std", "--package-root", ROOT,
        DEMO / f"{name}.syl", "--top", top, "--backend", "cpu-ref", "--fail-on-x",
        "--stimulus", path,
    ]
    if trace:
        command.extend(["--vcd", trace.with_suffix(".native.vcd")])
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if result.returncode:
        raise RuntimeError(f"native {top} replay failed\n{result.stdout}\n{replay}")
    if trace and not trace.with_suffix(".native.vcd").stat().st_size:
        raise RuntimeError(f"empty native waveform for {trace}")


def check(lib: Path, program: Program, image: bytes, seed: int, stalls: bool,
          options: argparse.Namespace, coverage: Coverage | None = None) -> Counter[str]:
    schedule = "random" if stalls else "eager"
    tag = f"{program.name}-{schedule}-{seed:08x}"
    directory = options.waves
    if directory and program.name in FIRMWARE:
        directory = directory / program.name
    trace = directory / f"{tag}.vcd" if directory else None
    if trace:
        trace.with_suffix(".bin").write_bytes(image)
        if program.source:
            trace.with_suffix(".s").write_text(program.source + "\n")
    replay = f"Replay with python3 tests/rv32/{Path(__file__).name} --case {program.name}"
    if program.name not in FIRMWARE:
        replay += f" --seed {seed:#x} --schedule {schedule} --length {options.length}"
    if options.native:
        replay += " --native"
    replay += " --waves NEW_DIRECTORY"
    sim = Simulation(lib, trace, native=options.native)
    driver = Driver(sim, program, image, seed, stalls, coverage)
    try:
        stats = driver.run()
    except AssertionError as error:
        history = "\n".join(driver.history)
        raise RuntimeError(
            f"{tag} cycle {driver.stats['cycles']}, after {driver.stats['retirements']} "
            f"retirements\n{history}\n{error}\n{replay}"
        ) from error
    finally:
        sim.close()
    if sim.stimulus is not None:
        if len(sim.stimulus) != 2 * stats["cycles"] + stats["resets"]:
            raise RuntimeError(f"incomplete native stimulus for {tag}")
        path = trace.with_suffix(".test.json") if trace else lib.parent / "native_test.json"
        replay_native(sim.stimulus, program.name in FIRMWARE, path, trace, replay)
        stats["native_replays"] += 1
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
    lib = build(work, True)
    for name, firmware in FIRMWARE.items():
        if options.case not in ("all", "soc", name):
            continue
        # Keep firmware.hex and the linked ELF beside the native replay.
        boot = (options.waves or work) / name
        source: list[str | Path] = ["--source", HERE / firmware.source] if firmware.source else []
        subprocess.run([sys.executable, DEMO / "firmware" / "build.py", boot, *source],
                       check=True)
        words = (boot / "firmware.hex").read_text().split()
        if len(words) != 1024:
            raise ValueError(f"expected 1024 boot words, got {len(words)}")
        image = b"".join(int(word, 16).to_bytes(4, "little") for word in words)
        previous = Path.cwd()
        try:
            os.chdir(boot)  # RTL and Syl both load firmware.hex relative to the process.
            stats = check(lib, Program(name, "", firmware.cause), image, 0, False, options)
        finally:
            os.chdir(previous)
        print(f"PASS Rv32Soc {name} {dict(stats)}", flush=True)


def main() -> None:
    cases = directed()
    names = ["all", "core", "soc", *FIRMWARE, "random", *(c.name for c in cases)]
    parser = argparse.ArgumentParser(
        description=__doc__, epilog="Set SYLC to a built compiler or run with Cargo on PATH."
    )
    parser.add_argument("--case", default="all", metavar="NAME", choices=names,
                        help="select a suite or program from " + ", ".join(names))
    parser.add_argument("--schedule", default="both", choices=["both", "eager", "random"],
                        help="core bus readiness, in addition to directed stalls")
    parser.add_argument("--seed", type=lambda n: int(n, 0), action="append",
                        help="32-bit stall and program seed, repeat for additional random programs")
    parser.add_argument("--length", type=int, default=1024,
                        help="random operations before EBREAK (default 1024)")
    parser.add_argument("--native", action="store_true",
                        help="also replay each checked trace on Syl's four-state cpu-ref backend")
    parser.add_argument("--waves", type=Path,
                        help="new directory for VCDs, native stimuli and per-case firmware images")
    options = parser.parse_args()
    if options.length < 1 or any(n < 0 or n > 0xFFFF_FFFF for n in options.seed or ()):
        parser.error("length must be positive and seeds must fit in an unsigned 32-bit number")
    tools = ["clang", "ld.lld", "verilator"]
    run_soc = options.case in ("all", "soc", *FIRMWARE)
    if run_soc:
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
        if options.case == "all" or not run_soc:
            core_suite(work, cases, options)
        if run_soc:
            soc_suite(work, options)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, AssertionError, subprocess.CalledProcessError) as error:
        sys.exit(f"RV32IM differential test failed: {error}")
