#!/usr/bin/env python3
"""Prove a standard SkidBuffer, expose a stalled overwrite and replay both designs.

Run after cargo build -p sylc. Supply --out-dir for a stable, new result tree.
All artifact paths in result.json are relative to that directory.
The trace checks verify source links for both native waveforms. With Icarus
they also compare all seven nonclock pins of each emitted design. The reports
in logs/evidence-{fault,fixed}.json tie the replay, first observed difference
and pre-update assertion to the bounded counterexample. Use --require-rtl in
CI or --no-rtl to run the formal and native stages alone.
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from rtl_test import compare_rtl, require
from trace_test import verify_traces

ROOT = Path(__file__).resolve().parents[2]
DESIGN = ROOT / "examples/formal/checked_skid.syl"
STD = ROOT / "examples/std"
TOP = "CheckedSkid"


def mutate(std: Path) -> None:
    # A second push under backpressure must update only the tail.
    std.mkdir(parents=True)
    for name in ["stream.syl", "contract.syl"]:
        shutil.copyfile(STD / name, std / name)
    path = std / "skid.syl"
    source = (STD / "skid.syl").read_text(encoding="utf-8")
    guard = "push and (not valid or pop) => up.payload,"
    require(source.count(guard) == 1, "expected one SkidBuffer head write guard")
    path.write_text(source.replace(guard, "push => up.payload,"), encoding="utf-8")


def verify(args: argparse.Namespace, out: Path) -> dict:
    logs = out / "logs"
    logs.mkdir()
    mutant = out / "mutant/std"
    mutate(mutant)

    def run(name: str, command: str, *options, std=STD, error=None, status=None):
        cmd = [
            args.sylc, command, DESIGN, "--no-std", "--std-root", std,
            "--diagnostics-format", "json", *options,
        ]
        cmd.extend(["--top", TOP])
        machine = status is not None or command in ("inspect", "trace")
        if machine:
            cmd.append("--json")
        proc = subprocess.run(cmd, cwd=ROOT, capture_output=True, timeout=args.timeout + 30)
        (logs / f"{name}.diagnostics.json").write_bytes(proc.stderr)
        if proc.stdout or not machine:
            (logs / (name + (".json" if machine else ".txt"))).write_bytes(proc.stdout)
        problem = f"{name} did not produce the expected result, see {logs}"
        require(proc.returncode == (1 if error else 0), problem)
        diagnostics = json.loads(proc.stderr)
        require(diagnostics["schema_version"] == 1, problem)
        errors = [d for d in diagnostics["diagnostics"] if d["severity"] == "error"]
        require([d["code"] for d in errors] == ([error] if error else []), problem)
        if error in ("E_TRACE_STALE", "E_TRACE_MAP"):
            require(not proc.stdout, "stale links must not be published")
            return errors
        if not machine:
            return errors
        result = json.loads(proc.stdout)
        require(result["schema_version"] == 1 and result["top"] == TOP, problem)
        if status:
            require(result["status"] == status, problem)
        if command == "trace":
            kind = "syl.trace-evidence" if "--witness" in options else "syl.trace"
            require(result["kind"] == kind, problem)
        return result

    common = [
        "--depth", str(args.depth), "--solver", args.solver, "--timeout", str(args.timeout),
        "--reset-cycles", "1", "--assume-stream", "up",
    ]
    proof = run("proof", "prove", *common, "--out-dir", out / "proof", status="proved")
    cover = run(
        "cover", "cover", *common, "--cover-stream", "down", "--out-dir", out / "cover",
        status="covered",
    )
    bad = run(
        "bmc", "prove", *common, "--bmc", "--out-dir", out / "bmc", std=mutant,
        error="E_FORMAL_ASSERTION", status="failed",
    )
    for result, mode in [(proof, "prove"), (cover, "cover"), (bad, "bmc")]:
        require(result["mode"] == mode and result["depth"] == args.depth
                and result["solver"] == args.solver, "unexpected formal job configuration")
        require(result["assertions"] == proof["assertions"] and len(result["assertions"]) == 2,
                "expected the same two StreamStable assertions in all jobs")
        require(result["environment"] == {
            "clock": "clk",
            "synchronous_reset": {"port": "rst", "cycles": 1, "active_high": True},
            "hold_valid_and_payload_after_stall": ["up"],
        }, "unexpected reset policy or assumptions")
    require(cover["goal"] == {"kind": "stall_then_transfer", "stream": "down"}
            and cover["cover_cycle"] == 4, "missing stall followed by a transfer")

    native = bad["native_replay"]
    require(native["status"] == "reproduced", "the solver failure did not replay")
    failure = native["failure"]
    require(failure["cycle"] == 4 and failure["module"] == "std.contract.StreamStable"
            and failure["path"] == proof["assertions"][1]
            and failure["message"].startswith("Stream payload changed during stall"),
            "the mutation must fail the payload check at the fourth edge")

    witness = out / "bmc/counterexample.json"
    stimulus = out / "regression.json"
    replay = run(
        "replay", "replay", "--witness", witness, "--stimulus-out", stimulus,
        "--vcd", out / "fault.vcd", std=mutant, status="reproduced",
    )
    require(replay["failure"] == failure and replay["stimulus_steps"] == 4
            and replay["witness_steps"] == 5, "standalone replay disagrees with BMC")
    require(stimulus.read_bytes() == (out / "bmc/stimulus.json").read_bytes(),
            "the shortest failing prefixes disagree")
    steps = json.loads(stimulus.read_bytes())
    require(len(steps) == 4 and all(step["clocks"] == ["clk"] for step in steps),
            "expected four rising edges")
    first, second = (step["drive"] for step in steps[1:3])
    require(first["up_valid"] == second["up_valid"] == "1" and second["down_ready"] == "0"
            and first["up_payload"] != second["up_payload"]
            and replay["sampled_ports"]["down_payload"] == second["up_payload"],
            "witness did not overwrite a stalled head with a different tail")

    # Run the identical portable inputs in the ordinary native simulator.
    sim = ["--stimulus", stimulus, "--strict-unique", "--fail-on-x"]
    errors = run("fault", "sim", *sim, std=mutant, error="E_SIM")
    require(f"cycle 4, {failure['path']}: {failure['message']}" in errors[0]["message"],
            "native simulation did not reproduce the same violation")
    run("fixed", "sim", *sim, "--vcd", out / "fixed.vcd")
    run("repaired_replay", "replay", "--witness", witness,
        error="E_REPLAY_MISMATCH", status="mismatch")

    # At the end of edge 3 both entries must be occupied and the first
    # payload must still be visible. Check that value independently of the
    # monitor, which samples before a rising edge.
    steps[2]["expect"] = {
        "up_ready": "0", "down_valid": "1", "down_payload": first["up_payload"],
    }
    checked = out / "checked-regression.json"
    checked.write_text(json.dumps(steps, indent=2) + "\n", encoding="utf-8")
    run("checked", "sim", "--stimulus", checked, "--strict-unique", "--fail-on-x")

    def emit(name: str, destination: Path) -> None:
        run(f"emit-{name}", "emit", "--out", destination, "--source-map",
            destination.with_suffix(".map.json"),
            std=STD if name == "fixed" else mutant)

    rtl = compare_rtl(out, args.rtl, args.timeout, emit)
    trace, trace_files = verify_traces(run, out, DESIGN, STD, mutant, TOP, steps, rtl)
    artifacts = {
        **trace_files,
        "proof": "proof/result.json",
        "cover": "cover/result.json",
        "cover_witness": "cover/" + cover["solver_witness"],
        "bmc": "bmc/result.json",
        "correct_rtl": "proof/design.sv",
        "fault_rtl": "bmc/design.sv",
        "mutation": "mutant/std/skid.syl",
        "counterexample": "bmc/counterexample.json",
        "stimulus": "regression.json",
        "checked_stimulus": "checked-regression.json",
        "replay": "logs/replay.json",
        "fault_vcd": "fault.vcd",
        "fixed_vcd": "fixed.vcd",
    }
    if rtl["status"] == "compared":
        artifacts.update(
            rtl_comparison="rtl/result.json", rtl_fixed_vcd="rtl/fixed.vcd",
            rtl_fault_vcd="rtl/fault.vcd", rtl_fixed_sv="rtl/fixed.sv", rtl_fault_sv="rtl/fault.sv",
        )
    for path in artifacts.values():
        require((out / path).stat().st_size > 0, f"empty artifact {path}")
    return {
        "schema_version": 1, "status": "passed", "top": TOP, "artifacts": artifacts,
        "solver": args.solver, "depth": args.depth, "environment": proof["environment"],
        "proof": proof["status"], "cover": cover["status"], "cover_cycle": cover["cover_cycle"],
        "mutant_bmc": bad["status"], "failure": failure, "replay": replay["status"],
        "witness_steps": replay["witness_steps"], "stimulus_steps": len(steps),
        "stalled_payload": first["up_payload"], "overwrite_payload": second["up_payload"],
        "mutant_sim": "failed", "fixed_sim": "passed", "rtl": rtl, "trace": trace,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sylc", type=Path, default=ROOT / "target/debug/sylc")
    parser.add_argument("--out-dir", type=Path,
                        help="new directory for results and waveforms, defaults under target/")
    rtl = parser.add_mutually_exclusive_group()
    rtl.add_argument("--require-rtl", dest="rtl", action="store_const", const="required",
                     help="fail if iverilog or vvp is unavailable")
    rtl.add_argument("--no-rtl", dest="rtl", action="store_const", const="off",
                     help="skip independent Icarus simulation")
    parser.set_defaults(rtl="auto")
    parser.add_argument("--solver", choices=["yices", "z3"], default="yices")
    parser.add_argument("--depth", type=int, default=8)
    parser.add_argument("--timeout", type=int, default=60, help="seconds per solver job")
    args = parser.parse_args()
    args.sylc = Path(shutil.which(args.sylc) or args.sylc).resolve()
    if args.depth < 4 or args.timeout < 1:
        parser.error("use --depth >= 4 and --timeout >= 1")
    try:
        if args.out_dir:
            out = args.out_dir.absolute()
            out.mkdir(parents=True)
        else:
            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            out = Path(tempfile.mkdtemp(prefix="formal-stream-", dir=target))
        # Source maps use the absolute output path. Use the same spelling
        # as the analyzed source files even under symlinks or ../ prefixes.
        out = out.resolve()
        result = verify(args, out)
        (out / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        print(json.dumps({**result, "out_dir": str(out)}))
        return 0
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as exc:
        print(f"stream verification failed: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
