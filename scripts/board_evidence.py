#!/usr/bin/env python3
"""Record simulations and routing estimates separately from operator observations.

Examples from the source root (no devices needed)
  python3 scripts/board_evidence.py build icebreaker target/ice
  python3 scripts/board_evidence.py build ecp5 target/rv32
  python3 scripts/board_evidence.py verify target/ice --check-sources

Use a fresh output directory for each command. Save the printed manifest hash
separately for later verification. A matching hash establishes file integrity.
It cannot establish who made an observation or which image a board ran.
"""

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path

from board_observation import EVENTS, capture, observations, read_capture
from board_results import (
    CLOCK_HZ,
    COMMANDS,
    ECP,
    ICE,
    PROFILES,
    ROOT,
    SERIAL,
    TOOLS,
    canonical,
    check_digest,
    digest,
    directory,
    input_files,
    read_json,
    require,
    run_result,
)
from hardware_gate import PROBES, compiler

COMPARE = {
    ICE: ["board.sv", "icebreaker.pcf", "logger.bin", "rtl-uart.bin"],
    ECP: ["soc.sv", "ecp5_test.lpf", "firmware.hex", "firmware.elf", "route.config",
          "lowered-uart.bin"],
}


@contextmanager
def output(path):
    require(not path.exists() and not path.is_symlink(), f"output already exists: {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent.resolve()) as tmp:
        stage = Path(tmp)
        yield stage
        path.mkdir()
        # Commit the manifest last. Never replace an existing destination.
        for item in sorted(stage.iterdir(), key=lambda p: p.name.endswith(".json")):
            item.rename(path / item.name)


def probe(tool, sylc):
    binary = shutil.which(sylc if tool == "sylc" else tool)
    require(binary, f"missing {tool}")
    result = subprocess.run([binary, *PROBES.get(tool, ["--version"])], cwd=ROOT, check=False,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=30)
    if tool == "icepack":
        require(result.returncode == 1 and "Usage:" in result.stdout and "icepack" in result.stdout,
                "unexpected icepack help output")
        version = None
    else:
        result.check_returncode()
        version = next((line for line in result.stdout.splitlines() if re.search(r"\d+\.\d+", line)), None)
        require(version, f"no version from {tool}")
    return {"version": version, "sha256": digest(Path(binary).resolve())}


def source_hashes(target):
    return {name: digest(ROOT / name) for name in input_files(target)}


def revision(target):
    # An exported tree or a dirty set of inputs has file hashes but no exact Git revision.
    if not (ROOT / ".git").exists() or not shutil.which("git"):
        return None
    if subprocess.check_output(["git", "status", "--porcelain", "--", *input_files(target)], cwd=ROOT):
        return None
    return subprocess.check_output(["git", "rev-parse", "HEAD"], text=True, cwd=ROOT).strip()


def document(path, target, inputs, tools, commit, runs, count):
    require(type(runs) is int and runs >= 1, "expected at least one run")
    results = [run_result(target, path / f"run-{i + 1}", inputs) for i in range(runs)]
    captures = [read_capture(path / f"observation-{i + 1}") for i in range(count)]
    image = PROFILES[target]["image"]
    first = results[0]
    differences = [name for name in COMPARE[target]
                   if any(run["files_sha256"][name] != first["files_sha256"][name] for run in results)]
    for key in ("simulation", "route_estimate"):
        if any(run[key] != first[key] for run in results):
            differences.append(key)
    require(not captures or image not in differences, "ambiguous image across runs")
    status = "single" if runs == 1 else ("different" if differences else "identical")
    return {
        "schema_version": 1, "target": target,
        "profile": {**PROFILES[target], "clock": "clk", "clock_hz": CLOCK_HZ, "seed": 1,
                    "uart": SERIAL},
        "command": [*COMMANDS[target], "NEW_DIR"], "source_revision": commit,
        "inputs_sha256": inputs, "tools": tools, "runs": results,
        "repeatability": {"status": status, "compared_files": COMPARE[target],
                          "differences": differences},
        "board": observations(target, captures, first["files_sha256"][image]),
    }


def verify(path, expected=None, check_sources=False):
    require(path.is_dir() and not path.is_symlink(), f"expected a bundle directory: {path}")
    manifest = path / "evidence.json"
    if expected is not None:
        require(expected == digest(manifest), "manifest SHA-256 mismatch")
    data = read_json(manifest)
    target, inputs, tools = data["target"], data["inputs_sha256"], data["tools"]
    require(target in PROFILES, "unknown target")
    require(isinstance(inputs, dict) and set(inputs) == set(input_files(target)), "wrong source set")
    for value in inputs.values():
        check_digest(value)
    if check_sources:
        require(inputs == source_hashes(target), "current sources differ from recorded inputs")
    commit = data["source_revision"]
    require(commit is None or re.fullmatch("[a-f0-9]{40}", commit), "invalid source revision")
    require(isinstance(tools, dict) and set(tools) == set(TOOLS[target]), "wrong tool set")
    for name, tool in tools.items():
        require(set(tool) == {"version", "sha256"}, f"wrong {name} metadata")
        check_digest(tool["sha256"])
        version = tool["version"]
        require(version is None if name == "icepack" else isinstance(version, str) and version.strip(),
                f"invalid {name} version")
    runs, count = len(data["runs"]), len(data["board"]["records"])
    directory(path, ["evidence.json", *(f"run-{i + 1}" for i in range(runs)),
                     *(f"observation-{i + 1}" for i in range(count))])
    derived = document(path, target, inputs, tools, commit, runs, count)
    for i, run in enumerate(derived["runs"]):
        for name, value in run["files_sha256"].items():
            require(value == data["runs"][i]["files_sha256"][name],
                    f"digest mismatch for run-{i + 1}/{name}")
    require(canonical(derived) == canonical(data), "manifest differs from retained evidence")
    return derived


def build(args, path):
    require(args.repeat > 0, "--repeat must be positive")
    sylc = args.sylc
    if not sylc:
        # Use the same compiler selection as the hardware gate.
        require(Path.cwd() == ROOT, "run build from the source root or specify --sylc")
        sylc = compiler()
    target = args.target
    tools = {name: probe(name, sylc) for name in TOOLS[target]}
    inputs = source_hashes(target)
    commit = revision(target)
    env = dict(os.environ, SYLC=str(Path(shutil.which(sylc)).resolve()), COLUMNS="4096",
               YOSYS_MAX_THREADS="2", PYTHONDONTWRITEBYTECODE="1")
    log = path / "flow.log"
    for i in range(args.repeat):
        print(f"Running {target} {i + 1}/{args.repeat}", file=sys.stderr, flush=True)
        dest = path / f"run-{i + 1}"
        with log.open("wb") as stream:
            result = subprocess.run([*COMMANDS[target], dest], cwd=ROOT, env=env, check=False,
                                    stdout=stream, stderr=subprocess.STDOUT)
        if result.returncode:
            print(log.read_text(errors="replace")[-4000:], file=sys.stderr)
            result.check_returncode()
        log.rename(dest / "flow.log")
    require(source_hashes(target) == inputs, "source files changed during build")
    return document(path, target, inputs, tools, commit, args.repeat, 0)


def attach(args, path):
    data = verify(args.bundle, args.expect_sha256)
    require(data["target"] == ICE, "ECP5 only has a package-level fixture")
    require(not data["board"]["records"], "import all captures together from the original build")
    for i in range(len(data["runs"])):
        name = f"run-{i + 1}"
        shutil.copytree(args.bundle / name, path / name, symlinks=True)
    for i, source in enumerate(args.captures):
        read_capture(source)
        shutil.copytree(source, path / f"observation-{i + 1}", symlinks=True)
    imported = document(path, ICE, data["inputs_sha256"], data["tools"], data["source_revision"],
                        len(data["runs"]), len(args.captures))
    require(imported["runs"] == data["runs"], "build changed during import")
    return imported


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="action", required=True)
    record = sub.add_parser("build", help="simulate, synthesize and route without programming a device")
    record.add_argument("target", choices=PROFILES)
    record.add_argument("dest", type=Path)
    record.add_argument("--repeat", type=int, default=2, help="independent builds (default 2)")
    record.add_argument("--sylc", default=os.environ.get("SYLC"), help="default $SYLC or Cargo build")
    check = sub.add_parser("verify", help="check hashes, timing, logs and raw bytes offline")
    check.add_argument("--check-sources", action="store_true", help="also compare checkout inputs")
    check.add_argument("--require-board", action="store_true", help="require both operator reset checks")
    add = sub.add_parser("import", help="copy an iCEBreaker build and attach reset captures")
    for cmd in (check, add):
        cmd.add_argument("bundle", type=Path)
        cmd.add_argument("--expect-sha256", help="trusted SHA-256 of the input evidence.json")
    add.add_argument("dest", type=Path)
    add.add_argument("captures", nargs="+", type=Path)
    observe = sub.add_parser("capture", help="save one iCEBreaker reset stream",
                             description="Arm while reset is held or before power-on using a separately "
                             "powered receiver. Save exactly 2048 records starting with sequence zero.")
    observe.add_argument("dest", type=Path)
    observe.add_argument("--image", type=Path, required=True, help="the exact logger.bin used")
    observe.add_argument("--board-id", required=True)
    observe.add_argument("--trigger", choices=EVENTS, required=True)
    source = observe.add_mutually_exclusive_group(required=True)
    source.add_argument("--port", help="read-only POSIX UART at 115200 8N1")
    source.add_argument("--raw", type=Path, help="8192-byte capture starting at reset")
    observe.add_argument("--observed-at", help="required UTC observation time for --raw")
    observe.add_argument("--timeout", type=float, default=10, help="live timeout in seconds")
    observe.add_argument("--operator", action="store_true", help="attest to a physical reset, board "
                         "and loaded image (default fixture, never counted as a board observation)")
    return parser.parse_args()


def main():
    args = parse_args()
    if args.action == "verify":
        path = args.bundle
        data = verify(path, args.expect_sha256, args.check_sources)
    elif args.action == "capture":
        with output(args.dest) as stage:
            result = capture(args, stage)
        print(canonical(result), end="")
        require(result["serial_error"] is None, result["serial_error"])
        return
    else:
        path = args.dest
        if args.action == "import":
            for source in (args.bundle, *args.captures):
                require(not path.resolve().is_relative_to(source.resolve()), "output inside input")
        with output(path) as stage:
            data = build(args, stage) if args.action == "build" else attach(args, stage)
            (stage / "evidence.json").write_text(canonical(data), encoding="utf-8")
            verify(stage)

    report = data["board"]
    print(canonical({"bundle": str(path), "target": data["target"], "board": report["status"],
                     "manifest_sha256": digest(path / "evidence.json"),
                     "image_sha256": data["runs"][0]["files_sha256"][data["profile"]["image"]],
                     "repeatability": data["repeatability"]["status"],
                     "estimated_mhz": [run["route_estimate"]["estimated_mhz"] for run in data["runs"]],
                     "simulation": data["runs"][0]["simulation"]}), end="")
    require(data["repeatability"]["status"] != "different", "independent results differ")
    require(not any(item["serial_error"] for item in report["records"]), "failed UART observation")
    if args.action == "verify" and args.require_board:
        require(report["status"] == "operator_reported_pass", "physical reset evidence incomplete")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, OverflowError,
            subprocess.SubprocessError) as exc:
        sys.exit(f"error: {exc}")
