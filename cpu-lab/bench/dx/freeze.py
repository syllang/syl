#!/usr/bin/env python3
"""Publisher-side DX freeze. Keep all input directories outside author trees."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
from meter import digest, host
from guard import identity, contract
from upstream import LIMI, VEXII, sources

TASKS = ("P2", "V1", "V2", "PRIV")
REGISTERED = "30665244a3c30d6a521f70c46a5c4bfa05abbe5a392cbd4297935cc6ba851ced"


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def tree_digest(root):
    """Commit to names and contents without exposing the private file list."""
    manifest = {}
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink(), "bundle contains a symlink")
        if path.is_file():
            manifest[str(path.relative_to(root))] = digest(path)
    require(manifest, "empty bundle")
    return hashlib.sha256(json.dumps(manifest, sort_keys=True).encode()).hexdigest()


def git(project, *args):
    return subprocess.check_output(["git", *args], cwd=project, text=True).strip()


def platform(project, family, tools, lock_path):
    project = project.resolve()
    require(Path(git(project, "rev-parse", "--show-toplevel")) == project, family)
    require(not git(project, "status", "--porcelain", "--ignored", "--untracked-files=all"),
            f"unclean or ignored input on {family}")
    revision = git(project, "rev-parse", "HEAD")
    info = {"family": family, "revision": revision, "tools": tools, "upstream": family != "Syl",
            "lock_sha256": digest(lock_path)}
    lock = json.loads(lock_path.read_bytes())
    if info["upstream"]:
        expected = LIMI if family == "limi" else VEXII
        require(lock["revision"] == expected, f"unregistered upstream {family}")
        require(sources(project) == lock["sources"], f"source drift on {family}")
        require(all(digest(Path(path)) == sha for path, sha in lock["jars"]), f"JAR drift on {family}")
        info["source_revision"] = expected
    else:
        sdk = lock_path.resolve().parent
        subprocess.run([sys.executable, "-IB", sdk / "install.py", "verify", sdk], check=True)
        require((project / "cores").resolve() == sdk / "cpu-lab/cores", "unexpected SDK link")
        require(Path(tools["SYLC"]["path"]).is_relative_to(sdk), "select the installed compiler")
    return info


def freeze(args):
    require(digest(HERE.parent / "registration.md") == REGISTERED, "changed registration")
    require(len(set(args.authors)) == 2 and all(x.strip() for x in args.authors), "two distinct authors")
    require(args.model.strip() and args.analyst.strip() and args.analyst not in args.authors, "identity")
    machine = host()
    tools = machine["tools"]
    require({"SYLC", "IVERILOG", "VVP"} <= tools.keys(), "missing tools")
    extra = identity(machine)
    contract(args.contract, TASKS, args.private)
    platforms = {}
    private = args.private.resolve()
    for name, project, lock in (("Syl", *args.syl), ("limi", *args.limi), ("VexiiRiscv", *args.vexii)):
        require(not private.is_relative_to(project.resolve()), "private material in author tree")
        for hidden in (args.contract, args.output):
            require(not hidden.resolve().is_relative_to(project.resolve()), "analyst input in author tree")
        platforms[name] = platform(project, name, tools, lock)
    schedule = []
    for i, task in enumerate(TASKS):
        ref = "limi" if task == "P2" else "VexiiRiscv"
        for j, author in enumerate(args.authors):
            order = ["Syl", ref]
            if (i+j) % 2:
                order.reverse()
            schedule.append({"author": author, "task": task, "order": order})
    hashes = {kind: {} for kind in ("questions", "faults", "assertions")}
    for task in TASKS:
        for kind, file in (("questions", "prompt.md"), ("faults", "fault.json"), ("assertions", "test.bin")):
            source = private / task / file
            require(source.stat().st_size, f"empty {kind} for {task}")
            hashes[kind][task] = digest(source)
    require(len(set(hashes["questions"].values())) == 4, "duplicate question")
    oracle = private / "test_oracle.py"
    require(oracle.is_file() and oracle.stat().st_size, "missing private black-box oracle")
    evidence = {
        "machine": {k: machine[k] for k in ("platform", "cpu", "affinity", "python", "environment")},
        "oracle_lab": str(HERE.parents[1]),
        "oracle_helpers": {name: digest(HERE.parents[1] / name) for name in (
            "tests/dx/test_pairs.py", "tests/dx/test_vexii.sv", "tests/reference_p/run_test.py",
            "tests/reference_p/core_test.sv", "reference/limi/regenerate.py", "reference/limi/mult_gen_0.sv")},
        "upstream_locks": {"limi": str(args.limi[1].resolve()), "VexiiRiscv": str(args.vexii[1].resolve())},
        "oracle_sha256": digest(oracle), "contract_sha256": digest(args.contract),
        "registration_sha256": REGISTERED, "model": args.model, "analyst": args.analyst,
        "schedule": schedule, "platforms": platforms, "tools_extra": extra,
        "private_sha256": tree_digest(private), **hashes,
        "protocol": {p.name: digest(p) for p in (HERE / "upstream.py", HERE / "freeze.py", HERE / "audit.py", HERE / "guard.py",
                      HERE.parent / "dx.py", HERE.parent / "pairs.py", HERE.parent / "meter.py")},
        "calibration_sha256": digest(args.calibration),
        "frozen_utc": datetime.now(timezone.utc).isoformat(),
    }
    calibration = json.loads(args.calibration.read_bytes())
    require(calibration["compiler_sha256"] == tools["SYLC"]["sha256"], "calibration compiler differs")
    require(calibration["sdk_lock_sha256"] == platforms["Syl"]["lock_sha256"], "SDK differs from calibration")
    for task in TASKS:
        row = calibration[task]
        require(row["retired"] > 0 and row["reference_rtl"], f"uncalibrated {task}")
        for name in ("image.bin", "syl/core.sv", "syl/trace.log", "ref/trace.log", "negative.log"):
            require(digest(args.calibration.parent / task / name) == row["sha256"][name],
                    f"changed calibration evidence {task}")
    with args.output.open("x") as stream:
        json.dump(evidence, stream, indent=2, sort_keys=True)
        stream.write("\n")
    print(digest(args.output), args.output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--authors", nargs=2, required=True)
    for name in ("analyst", "model"):
        parser.add_argument("--" + name, required=True)
    for name in ("syl", "limi", "vexii"):
        parser.add_argument("--" + name, type=Path, nargs=2, metavar=("CLEAN_TREE", "LOCK"), required=True)
    for name in ("private", "contract", "output", "calibration"):
        parser.add_argument("--" + name, type=Path, required=True)
    freeze(parser.parse_args())
