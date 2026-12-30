#!/usr/bin/env python3
"""Cross-check CheckedSkid recordings from the Python SDK and both native examples.

Run python3 -IB tests/bindings/interop_test.py --sylc /path/to/sylc with Cargo and sbt on PATH.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCALA = ROOT / "bindings/scala"
RUST = [
    "cargo",
    "run",
    "--locked",
    "--quiet",
    "--manifest-path",
    "bindings/rust/Cargo.toml",
    "--example",
    "session",
    "--",
]
HEAD = "buffered.head"
TAIL = "buffered.tail"


def check(condition, evidence):
    if not condition:
        raise AssertionError(evidence)


def run(command, *, cwd=ROOT, reject=None):
    result = subprocess.run(
        command,
        cwd=cwd,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=300,
        check=False,
    )
    if reject is None:
        check(result.returncode == 0, result.stdout)
    else:
        check(result.returncode > 0 and reject in result.stdout, result.stdout)
    return result.stdout


def record_python(design, path, fail):
    from syltest import Mismatch

    try:
        with design.sim(record=path) as dut:
            dut.reset(drive={"up_valid": 0, "down_ready": 0, "up_payload": 0})
            for word in (17, 34):
                dut.step(drive={"up_valid": 1, "up_payload": word})
            values = dut.read(HEAD, TAIL)
            check(int(values[HEAD]) == 17 and int(values[TAIL]) == 34, values)
            dut.expect("buffered.full", 0 if fail else 1)
    except Mismatch as error:
        check(fail and error.terminal and error.cycle == 3 and error.path == "buffered.full", error)
    else:
        check(not fail, "Missing intentional Python mismatch")


def inspect_trace(path, fail):
    header, *frames, end = map(json.loads, path.read_bytes().splitlines())
    check(header["kind"] == "syltest.session" and header["ready"]["top"] == "CheckedSkid", path)
    check(end == {"end": len(frames)}, path)
    replies = [frame["reply"] for frame in frames]
    for signal, bits in [(HEAD, "00010001"), (TAIL, "00100010")]:
        check(any(r.get("values", {}).get(signal) == bits for r in replies), (path, signal))
    last = replies[-1]
    check(last["cycle"] == 3 and all(r["ok"] for r in replies[:-1]), path)
    if fail:
        check(not last["ok"] and last["terminal"] and last["error"]["code"] == "mismatch", last)
    else:
        check(last["ok"], last)
    return len(frames), last["step"], last.get("error")


def damage_observation(source, target):
    rows = list(map(json.loads, source.read_bytes().splitlines()))
    values = next(r["reply"]["values"] for r in rows[1:-1] if HEAD in r["reply"].get("values", {}))
    check(values[HEAD] == "00010001", values)
    values[HEAD] = "00010000"
    target.write_bytes(
        b"".join(json.dumps(row, separators=(",", ":")).encode() + b"\n" for row in rows)
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--sylc", type=Path, default=os.environ.get("SYLC", ROOT / "target/debug/sylc")
    )
    compiler = parser.parse_args().sylc.absolute()
    check(compiler.is_file(), f"Missing sylc at {compiler}")
    os.environ["SYLC"] = str(compiler)
    sys.path.insert(0, str(ROOT / "bindings/python/src"))
    from syltest import Design, ReplayError

    design = Design("examples/formal/checked_skid.syl", "CheckedSkid", cwd=ROOT, sylc=compiler)
    with tempfile.TemporaryDirectory(dir=SCALA, prefix="interop ") as folder:
        traces = {
            (author, fail): Path(folder) / f"{author}-{'failure' if fail else 'pass'}.jsonl"
            for author in ("python", "rust", "scala")
            for fail in (False, True)
        }
        changed = Path(folder) / "changed.jsonl"
        commands = []

        # Only controlled relative paths enter sbt's command parser, even for a checkout with spaces.
        def scala(action, path):
            commands.append(
                f'runMain syltest.SessionExample {action} "{path.relative_to(SCALA).as_posix()}"'
            )

        for fail, action in [(False, "record"), (True, "record-failure")]:
            record_python(design, traces["python", fail], fail)
            run([*RUST, action, traces["rust", fail]])
            scala(action, traces["scala", fail])
        damage_observation(traces["python", False], changed)
        expected = []
        for (author, fail), path in traces.items():
            if author != "scala":
                requests, _, _ = inspect_trace(path, fail)
                expected.append((str(requests), "mismatch" if fail else "pass"))
                scala("verify", path)

        # The last run must fail on the changed reply. Check every positive result too.
        scala("verify", changed)
        output = run(
            ["sbt", "-batch", ";" + ";".join(commands)],
            cwd=SCALA,
            reject="syltest.ReplayError: reply differs",
        )
        check(re.findall(r"verified (\d+) requests at cycle 3, (\w+)", output) == expected, output)

        for (author, fail), path in traces.items():
            requests, steps, failure = inspect_trace(path, fail)
            if author != "python":
                report = design.replay_session(path)
                check((report.requests, report.steps, report.cycle) == (requests, steps, 3), report)
                check(report.failure == failure, report)
            if author != "rust":
                output = run([*RUST, "verify", path])
                check(f"verified {steps} steps and 3 committed cycles" in output, output)
                outcomes = re.findall(r"^reproduced (\w+)", output, re.MULTILINE)
                check(outcomes == (["mismatch"] if fail else []), output)
            print(f"verified {path.name} with both other SDKs")

        run([*RUST, "verify", changed], reject="response differed after step")
        try:
            design.replay_session(changed)
        except ReplayError as error:
            check("diverged at request" in str(error), error)
        else:
            raise AssertionError("Python accepted an altered internal observation")
        print("6 recordings, 12 cross-language verifications, 3 rejections")


if __name__ == "__main__":
    main()
