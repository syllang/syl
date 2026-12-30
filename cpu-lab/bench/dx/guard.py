#!/usr/bin/env python3
"""Coordinator-only identity, fault and review checks for W4."""
import argparse
import hashlib
import time
import json
import os
from pathlib import Path
import re
import shutil
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
from meter import digest, host


def need(value, message):
    if not value:
        raise ValueError(message)


def identity(machine):
    extra = {}
    for name in ("java", "clang", "ld.lld", "python3", "git", "iverilog", "vvp", "sylc"):
        located = shutil.which(name)
        need(located and Path(located).is_absolute(), f"missing absolute PATH entry for {name}")
        path = Path(located).resolve(strict=True)
        extra[name] = {"path": str(path), "sha256": digest(path)}
    for key in ("IVERILOG", "VVP", "SYLC"):
        need(machine["tools"].get(key) == extra[key.lower()], f"{key} differs from PATH invocation")
    need(Path(sys.executable).resolve() == Path(extra["python3"]["path"]), "Python mismatch")
    need(all(Path(p).is_absolute() for p in os.environ["PATH"].split(os.pathsep)), "relative PATH")
    return extra


def contract(path, tasks, private):
    rows = json.loads(path.read_bytes())
    need(set(rows) == set(tasks), "missing fault contract")
    for task, row in rows.items():
        reference = "limi" if task == "P2" else "VexiiRiscv"
        need(isinstance(row["effect"], str) and row["effect"].strip(), "describe the paired effect")
        need(set(row["signatures"]) == {"Syl", reference}, "unpaired signature")
        rule = json.loads((private / task / "fault.json").read_bytes())
        for platform, signatures in row["signatures"].items():
            need(isinstance(signatures, list) and signatures and
                 all(re.fullmatch("[a-f0-9]{64}", x) for x in signatures), "missing exact signature")
            old, new = rule.get("common", rule.get(platform))
            need(old and new and old != new and "\n" not in old + new, "invalid mutation")
    return rows


def verify_seal(locked, private, spec):
    from freeze import TASKS, tree_digest
    need(tree_digest(private) == locked["private_sha256"], "private input drift")
    need(digest(spec) == locked["contract_sha256"], "fault contract drift")
    return contract(spec, TASKS, private)


def preflight(args):
    from freeze import platform, git
    locked = json.loads(args.freeze.read_bytes())
    need(digest(args.freeze) == args.sha256, "freeze digest mismatch")
    machine = host()
    need(all(machine[k] == v for k, v in locked["machine"].items()), "different machine or environment")
    tools = identity(machine)
    need(tools == locked["tools_extra"], "PATH or executable changed")
    for name, sha in locked["protocol"].items():
        path = HERE / name if (HERE / name).is_file() else HERE.parent / name
        need(digest(path) == sha, "changed recorder or public protocol")
    verify_seal(locked, args.private, args.contract)
    for name, sha in locked["oracle_helpers"].items():
        need(digest(Path(locked["oracle_lab"]) / name) == sha, "oracle helper drift")
    need(digest(HERE.parent / "registration.md") == locked["registration_sha256"], "registration drift")
    need(str(HERE.parents[1]) == locked["oracle_lab"] == os.getenv("DX_ROOT"), "wrong DX_ROOT")
    record = platform(args.root, args.platform, machine["tools"], args.lock)
    need(record == locked["platforms"][args.platform], "start or lock drift")
    need(git(args.root, "rev-parse", "HEAD") == record["revision"], "start changed")
    for hidden in (args.private, args.contract, args.freeze, args.lock):
        need(not hidden.resolve().is_relative_to(args.root.resolve()), "analyst inputs in author tree")
    need(not args.output.resolve().is_relative_to(args.root.resolve()), "store receipt outside author tree")
    with args.output.open("x") as stream:
        json.dump({"checked_ns": time.monotonic_ns(), "root": str(args.root.resolve()), "freeze": args.sha256,
                   "platform": args.platform, "machine": machine, "tools": tools,
                   "start": record}, stream, indent=2)


def check_change(before, after, old, new):
    # A token replacement in one new line preserves the patch layout.
    # Ignore only Git blob IDs. A layout change requires independent review.
    def normalized(path):
        return [line for line in path.read_bytes().splitlines(keepends=True)
                if not re.fullmatch(rb"index [0-9a-f]+\.\.[0-9a-f]+( [0-7]+)?\n", line)]
    left, right = normalized(before), normalized(after)
    need(len(left) == len(right), "fault patch changed shape")
    changes = [(a, b) for a, b in zip(left, right) if a != b]
    need(len(changes) == 1, "expected one changed fault line")
    a, b = changes[0]
    need(a.startswith(b"+") and not a.startswith(b"+++") and a.count(old.encode()) == 1
         and a.replace(old.encode(), new.encode()) == b, "wrong fault mutation")


def check_receipt(receipt, meta, events, locked, sha):
    platform = meta["platform"]
    need(receipt["freeze"] == sha and receipt["root"] == str(Path(meta["root"]).resolve())
         and receipt["platform"] == platform and receipt["tools"] == locked["tools_extra"]
         and receipt["start"] == locked["platforms"][platform], "wrong preflight")
    need(0 < receipt["checked_ns"] <= events[0]["monotonic_ns"], "late preflight")
    need(all(receipt["machine"][k] == v for k, v in locked["machine"].items())
         and receipt["machine"]["tools"] == meta["host"]["tools"], "preflight environment drift")


def check_trial(folder, meta, result, events, locked, sha, private, contracts):
    receipt = json.loads((folder / "preflight.json").read_bytes())
    check_receipt(receipt, meta, events, locked, sha)
    platform, task = meta["platform"], meta["task"]
    feedback = [r for r in events if r["kind"] == "feedback"]
    faults = [r for r in feedback if r["role"] == "fault"]
    need(len(faults) == 1, "expected one fault")
    fault = faults[0]
    need(fault["stage"] == "repair" and not fault["ok"] and fault["returncode"] == 1
         and not fault["timed_out"], "not a semantic rejection")
    rule = json.loads((private / task / "fault.json").read_bytes())
    old, new = rule.get("common", rule.get(platform))
    run = fault["evidence"]
    need(re.fullmatch("run-[0-9]+", run), "invalid evidence path")
    check_change(folder / "implementation.diff", folder / (run + "-before.diff"), old, new)
    lines = (folder / run / "stderr").read_bytes().splitlines()
    need(lines and lines[-1].startswith(b"ValueError: ") and
         hashlib.sha256(lines[-1]).hexdigest() in contracts[task]["signatures"][platform],
         "unregistered fault signature")
    repaired_work = None
    repaired_trace = None
    for row in feedback:
        if row["role"] not in ("oracle", "warm", "fault"):
            continue
        argv = row["argv"]
        need(argv[:3] == [locked["tools_extra"]["python3"]["path"], "-IB",
                          str(private.resolve() / "test_oracle.py")], "unexpected oracle command")
        warm = row["role"] == "warm"
        if warm:
            need(argv[-1] == "--warm", "missing warm mode")
        tail = argv[3:-1] if warm else argv[3:]
        options = {"--task", "--platform", "--project", "--lab", "--work"}
        if platform != "Syl":
            options.add("--lock")
        need(len(tail) == 2 * len(options) and set(tail[::2]) == options, "unexpected oracle flags")
        values = dict(zip(tail[::2], tail[1::2]))
        need((values["--task"], values["--platform"], values["--project"]) ==
             (task, platform, meta["root"]), "wrong oracle input")
        need(values["--lab"] == locked["oracle_lab"], "unexpected lab")
        if platform != "Syl":
            need(values["--lock"] == locked["upstream_locks"][platform], "unexpected classpath")
        work = Path(values["--work"])
        need(work.is_absolute() and not work.resolve().is_relative_to(Path(meta["root"]).resolve()),
             "build in author tree")
        if not row["ok"]:
            continue
        capture = row["evidence"]
        need(re.fullmatch("run-[0-9]+", capture), "invalid capture path")
        lines = (folder / capture / "stdout").read_text(errors="replace").splitlines()
        need(lines and re.fullmatch(rf"Verified {task} [1-9][0-9]* [a-f0-9]{{64}}", lines[-1]),
             "missing oracle success signature")
        if warm:
            need(work == repaired_work and lines[-1] == repaired_trace, "different warm build or trace")
        elif row["stage"] == "repair" and row["role"] == "oracle":
            repaired_work, repaired_trace = work, lines[-1]
    review = json.loads((folder / "review.json").read_bytes())
    need(review["reviewer"] == locked["analyst"] and review["reviewer"] != meta["author"]
         and review["result_sha256"] == digest(folder / "result.json")
         and review["preflight_sha256"] == digest(folder / "preflight.json")
         and review["effect"] == contracts[task]["effect"], "unbound observer review")
    for key in ("isolation", "equivalent_fault", "active_bindings", "final_replay", "record_matches"):
        need(review[key] is True, f"observer did not verify {key}")
    for key in ("duplicate_fact_count", "changed_files", "internal_source_reads", "manual_steps"):
        need(review[key] == result[key], f"observer disagreement on {key}")
    need(review["notes"].strip() and digest(folder / "observation.log") == review["observation_sha256"],
         "missing observation evidence")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("freeze", "private", "contract", "root", "lock", "output"):
        cli.add_argument("--" + key, type=Path, required=True)
    cli.add_argument("--platform", choices=("Syl", "limi", "VexiiRiscv"), required=True)
    cli.add_argument("--sha256", required=True)
    preflight(cli.parse_args())
