"""Inject a single RTL source defect at a time and require the expected assertion."""

import json
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from formal_test import LAB, SYLC
from model_test import LINK_IN, PORT_IN


def faults():
    a = dict(req_valid=1, req_token=1, req_data=231)
    grant = dict(grant_valid=1, grant_token=1)
    send = dict(grant, cmd_ready=1)
    reply = dict(rsp_valid=1, rsp_token=1)
    yield ("wrong-owner", "and (grant_token eq owner)", "", [a, dict(grant, grant_token=2)],
           "Wrong effect authorization")
    yield ("wrong-path", "and not squash", "", [a, dict(grant, cancel=1)],
           "Wrong effect authorization")
    yield ("replay", "send => 3", "send => 2", [a, send, send], "Missing or duplicate command")
    yield ("drop-command", "active and (phase eq 2)", "active and (phase eq 2) and not squash",
           [a, grant, dict(local_reset=1)], "Missing or duplicate command")
    yield ("bad-payload", "cmd_data := word", "cmd_data := req_data",
           [a, dict(grant, req_data=231), {}], "Command data mismatch")
    yield ("lost-fast-response", "((phase eq 3) or send)", "(phase eq 3)",
           [a, dict(send, **reply)], "Wrong response")
    yield ("late-wakeup", "discard := killed or squash", "discard := squash",
           [a, send, dict(cancel=1), reply], "Missing or spurious drain")
    yield ("freeze-leak", "active and not freeze and", "active and",
           [dict(valid=1, payload=100), dict(ready=1, stall=1)], "Frozen slot capacity mismatch")
    yield ("unknown", "", "", [a, dict(grant, grant_valid="x")], "assertion condition is unknown")


def run(work):
    work.mkdir(parents=True)
    for folder in ["packages/protocol", "tests/protocol"]:
        shutil.copytree(LAB / folder, work / folder, ignore=shutil.ignore_patterns("*.py", "*.md"))
    path = work / "packages/protocol/ports.syl"
    baseline = path.read_text()
    for name, old, new, drives, message in faults():
        if old and baseline.count(old) != 1:
            raise ValueError(f"{name} no longer has a unique injection point")
        path.write_text(baseline.replace(old, new) if old else baseline)
        if name == "freeze-leak":
            top, source, ports, params = "CheckedSlot", "slot", dict(LINK_IN, tag=3), []
        else:
            spec = "true" if name == "late-wakeup" else "false"
            top, source, ports, params = "CheckedPort", "effect", PORT_IN, ["--param", "SPECULATIVE=" + spec]
        stimulus = [dict(clocks=["clk"], drive={key: row.get(key, 0) for key in ports})
                    for row in [dict(rst=1), *drives]]
        trace = work / f"{name}.json"
        trace.write_text(json.dumps(stimulus))
        result = subprocess.run([SYLC, "sim", "--top", top, "--package-root", ".", "--std-root",
                                 LAB.parent / "examples/std", *params, f"tests/protocol/{source}_test.syl",
                                 "--stimulus", trace, "--fail-on-x"], cwd=work, capture_output=True, text=True)
        (work / f"{name}.log").write_text(result.stderr)
        if result.returncode == 0 or message not in result.stderr.splitlines()[0]:
            raise RuntimeError(f"{name} did not trigger {message!r}\n{result.stderr}")
        print("REJECTED", name, result.stderr.splitlines()[0])


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve())
