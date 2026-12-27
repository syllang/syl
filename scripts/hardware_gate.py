#!/usr/bin/env python3
"""Run all hardware checks, or select groups with --group. Tools must be on PATH.
See .github/workflows/hardware.yml for the pinned Linux builds.
"""

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LOGIC = {"verilator", "iverilog", "vvp", "yosys"}
RTL = LOGIC | {"make", "g++"}
FORMAL = {"sby", "yosys", "yosys-smtbmc", "yices-smt2"}
GROUPS = {
    "logic": LOGIC,
    "rtl": RTL | {"cc"},
    "formal": FORMAL | {"z3", "iverilog", "vvp"},
    "dma": RTL | {"abc"},
    "board": RTL | {"yosys-config", "nextpnr-ice40", "icepack"},
    "rv32": RTL | FORMAL | {"clang", "ld.lld", "llvm-objcopy", "nextpnr-ecp5"},
}
PROBES = {
    "iverilog": ["-V"], "vvp": ["-V"], "yosys": ["-V"],
    "yosys-config": ["--datdir"], "yosys-smtbmc": ["-h"],
    "icepack": ["-h"], "abc": ["-s", "-q", "version"],
}


def preflight(groups, work):
    tools = {"cargo", "rustc", "python3", "bash"}.union(*(GROUPS[g] for g in groups))
    for tool in sorted(tools):
        name = tool
        if tool == "abc":
            candidates = ("yosys-abc", "berkeley-abc", "abc")
            name = os.environ.get("ABC") or next((n for n in candidates if shutil.which(n)), tool)
            os.environ["ABC"] = name
        cmd = [name, *PROBES.get(tool, ["--version"])]
        result = subprocess.run(cmd, cwd=work, text=True, check=False, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, timeout=20)
        output = result.stdout.strip()
        # icepack prints usage and exits 1 even for -h.
        if tool == "icepack":
            ok = result.returncode == 1 and "Usage:" in output and "icepack" in output
        elif tool == "yosys-config":
            ok = result.returncode == 0 and bool(output)
            if ok and not (Path(output) / "ice40/cells_sim.v").is_file():
                raise RuntimeError(f"missing iCE40 simulation cells under {output}")
        elif tool == "yosys-smtbmc":
            ok = result.returncode == 0 and "yosys-smtbmc" in output
        else:
            version = re.search(r"^.*\d+\.\d+.*$", output, re.MULTILINE)
            ok = result.returncode == 0 and version is not None
            if version:
                output = version.group().strip()
        if not ok:
            raise RuntimeError(f"invalid probe {shlex.join(cmd)} (exit {result.returncode}): {output}")
        print(f"{name}: {output.splitlines()[0]}", flush=True)
    if "rv32" in groups:
        # Check that this clang targets RV32IM and can link with LLD.
        subprocess.run([sys.executable, "examples/rv32/firmware/build.py", work / "boot"],
                       check=True)


def run(*cmd):
    print(f"\n$ {shlex.join(cmd)}", flush=True)
    result = subprocess.run(cmd, text=True, check=False, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    if not result.stdout.strip():
        raise RuntimeError(f"no results from {shlex.join(cmd)}")
    if re.search(r"^\s*skip(?:ped|ping)?\b", result.stdout, re.IGNORECASE | re.MULTILINE):
        raise RuntimeError(f"hardware check skipped by {shlex.join(cmd)}")
    return result.stdout


def cargo_test(suite, *filters, package="sylc"):
    output = run("cargo", "test", "--locked", "-p", package, "--test", suite,
                 "--", "--show-output", *filters)
    if not re.search(r"^test result: ok\. [1-9]", output, re.MULTILINE):
        raise RuntimeError(f"no tests passed for {suite} {' '.join(filters)}")


def compiler():
    # Use Cargo's actual artifact so target directory overrides work.
    result = subprocess.run(
        ["cargo", "build", "--locked", "-p", "sylc", "--bin", "sylc",
         "--message-format=json-render-diagnostics"],
        check=True, stdout=subprocess.PIPE, text=True,
    )
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if item.get("executable") and item["target"]["name"] == "sylc":
            return item["executable"]
    raise RuntimeError("Cargo did not produce sylc")


def check(group, work):
    print(f"\n=== {group} ===", flush=True)
    if group == "logic":
        for suite in (
            "fixed_point_test", "checked_fsm_test", "elastic_pipeline_test", "fixed_pipeline_test",
        ):
            cargo_test(suite, package="syl_sim")
    elif group == "rtl":
        for suite in ("import_sv_test", "csr_test", "model_examples_test"):
            cargo_test(suite)
        for module in ("build_test", "build_image_test", "synth_test"):
            cargo_test("cli_test", module + "::")
        run(sys.executable, "scripts/model_examples_test.py")
    elif group == "formal":
        # The Rust suite requires Yices. Also replay the Stream fault using Z3.
        cargo_test("formal_test")
        run(sys.executable, "tests/formal/stream_test.py", "--sylc", os.environ["SYLC"],
            "--solver", "z3", "--require-rtl", "--out-dir", str(work / "stream-z3"))
    elif group == "dma":
        cargo_test("sim_workloads_test", "axi::")
        for script in ("axi_lite_test.py", "axi_dma_test.py"):
            run(sys.executable, f"tests/formal/{script}")
    elif group == "board":
        cargo_test("cli_test", "board_test::")
        cargo_test("verilator_sim_test", "peripheral_traces_match_verilator")
        run("bash", "scripts/check_icebreaker.sh", "--bitstream", str(work / "icebreaker"))
    elif group == "rv32":
        run("bash", "tests/rv32/muldiv_test.sh")
        run(sys.executable, "tests/rv32/pipeline_test.py")
        run("bash", "tests/rv32/protocol_test.sh")
        run(sys.executable, "tests/rv32/programs_test.py")
        run(sys.executable, "tests/rv32/rv32_differential_test.py")
        run(sys.executable, "tests/rv32/decode_test.py")
        run(sys.executable, "tests/rv32/soc_test.py", "--native", "--route")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group", choices=GROUPS, action="append",
                        help="repeat to combine groups. Logic covers FIR, FSM and typed pipelines")
    parser.add_argument("--preflight", action="store_true",
                        help="only probe tools and build firmware if rv32 is selected")
    args = parser.parse_args()
    groups = dict.fromkeys(args.group or GROUPS)
    os.chdir(ROOT)
    (ROOT / "target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="hardware-", dir=ROOT / "target") as work:
        # Yosys 0.69 waits for ABC to echo a complete source command. Readline
        # truncates that echo when the temporary script path exceeds COLUMNS.
        os.environ.update(TMPDIR=work, SYL_REQUIRE_FORMAL="1", SYL_REQUIRE_RTL="1",
                          PYTHONDONTWRITEBYTECODE="1", COLUMNS="4096", YOSYS_MAX_THREADS="2")
        preflight(groups, Path(work))
        if not args.preflight:
            os.environ["SYLC"] = compiler()
            for group in groups:
                started = time.monotonic()
                check(group, Path(work))
                print(f"PASS {group} in {time.monotonic() - started:.1f}s", flush=True)
    print(f"PASS {'preflight' if args.preflight else 'hardware'} ({', '.join(groups)})")


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f"hardware gate failed: {error}")
