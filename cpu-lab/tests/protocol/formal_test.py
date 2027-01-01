"""Compare an eight-edge BMC against unbounded ABC PDR, then reach boundary events."""

import os
from pathlib import Path
import subprocess
import sys

LAB = Path(__file__).resolve().parents[2]
SYLC = os.environ.get("SYLC", "sylc")


def cases():
    yield "lockstep", "CheckedLockstep", "lockstep", [], ["resumed"]
    for collapse in ("true", "false"):
        for hold in ("true", "false"):
            yield f"stage-{collapse}-{hold}", "CheckedLink", "link", [
                f"COLLAPSE={collapse}", f"HOLD={hold}", "DEPTH=0",
            ], ["dropped"]
    for depth in (1, 3):
        yield f"elastic-{depth}", "CheckedLink", "link", [f"DEPTH={depth}"], ["replaced"]
    yield "freeze", "CheckedSlot", "slot", [], ["replaced"]
    for spec in ("false", "true"):
        goals = ["immediate", "resumed"]
        if spec == "true":
            goals.append("drained")
        yield f"port-{spec}", "CheckedPort", "effect", [f"SPECULATIVE={spec}"], goals


def args(top, source, params):
    return [
        "--std-root", "../examples/std", "--package-root", ".", "--top", top,
        *(arg for binding in params for arg in ("--param", binding)),
        f"tests/protocol/{source}_test.syl",
    ]


def prove(root):
    for label, top, source, params, goals in cases():
        work = root / label
        options = [*args(top, source, params), "--depth", "8"]
        subprocess.run([SYLC, "prove", "--bmc", *options, "--out-dir", work], cwd=LAB, check=True)
        # Reuse the compiler's harness, reset, property counts and assumptions.
        project = (work / "formal.sby").read_text()
        if "mode bmc" not in project or "smtbmc --presat yices" not in project:
            raise RuntimeError("unexpected SBY backend")
        project = project.replace("mode bmc", "mode prove").replace("smtbmc --presat yices", "abc pdr")
        (work / "pdr.sby").write_text(project)
        subprocess.run(["sby", "pdr.sby"], cwd=work, check=True)
        for goal in goals:
            subprocess.run([SYLC, "cover", *options, "--goal", goal,
                            "--out-dir", work / goal], cwd=LAB, check=True)
        print("PASS", label, "BMC + PDR +", *goals, flush=True)


if __name__ == "__main__":
    prove(Path(sys.argv[1]).resolve())
