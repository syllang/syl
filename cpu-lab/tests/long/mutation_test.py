"""Prove a bad multiplier datapath in Syl fails before batch measurements."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from replay_test import LAB, native_replay


def run(args):
    out = args.out.resolve()
    out.mkdir(parents=True)
    candidate = out / "mutant"
    shutil.copytree(args.lab / "manual", candidate)
    binding = candidate / "bindings" / "v0.syl"
    binding.chmod(binding.stat().st_mode | 0o600)
    text = binding.read_text()
    expression = "m_valid => m_value,"
    if text.count(expression) != 1:
        raise ValueError("manual multiply return changed, update mutation site")
    binding.write_text(text.replace(expression, "m_valid => m_value + 1,"))
    with (out / "failure.log").open("w") as log:
        result = subprocess.run([sys.executable, "-IB", HERE / "run_test.py", "--lab", args.lab,
                                 "--binding", candidate, "--sylc", args.sylc, "--profile", "single",
                                 "--out", out / "test"], stdout=log, stderr=subprocess.STDOUT)
    cross = out / "test" / "single" / "cross"
    if result.returncode != 1 or (cross.parent / "run-0").exists():
        raise RuntimeError("mutant did not block measurement")
    replay = native_replay(cross, args.sylc)
    error = replay["first"]
    if (error["field"] != "data" or error["order"] != 2
            or error["actual"] != (error["expected"] + 1) & 0xffffffff):
        raise RuntimeError(error)
    if json.loads((cross / "replay" / "first.json").read_text()) != error:
        raise RuntimeError("RTL replay mismatch")
    (out / "report.json").write_text(json.dumps(replay, indent=2))
    print(replay)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--lab", type=Path, default=LAB)
    parser.add_argument("--sylc", default=os.environ.get("SYLC", "sylc"))
    parser.add_argument("--out", type=Path, required=True)
    run(parser.parse_args())
