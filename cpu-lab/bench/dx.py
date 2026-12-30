#!/usr/bin/env python3
"""Record a developer trial in a dedicated downstream Git worktree."""

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import subprocess
import time

from meter import digest, host, measure, rank, write_json


STAGES = ("install", "learn", "implement", "repair")
ATTESTATIONS = (
    "zero_core_edits", "unique_facts", "no_scheduler_reads",
)


def git(root, *args):
    return subprocess.run(
        ["git", *args], cwd=root, capture_output=True, check=True,
        env=dict(os.environ, GIT_NO_LAZY_FETCH="1"),
    ).stdout


def now():
    return {
        "monotonic_ns": time.monotonic_ns(),
        "utc": datetime.now(timezone.utc).isoformat(),
    }


def append(folder, event):
    with (folder / "events.jsonl").open("a") as stream:
        stream.write(json.dumps({**now(), **event}, allow_nan=False) + "\n")


def load(folder):
    return json.loads((folder / "trial.json").read_bytes())


def read_events(folder):
    return [json.loads(line) for line in (folder / "events.jsonl").read_text().splitlines()]


def start(args):
    root = args.root.resolve()
    if Path(os.fsdecode(git(root, "rev-parse", "--show-toplevel").strip())) != root:
        raise ValueError("set --root to the dedicated worktree root")
    if git(root, "status", "--porcelain", "-z", "--untracked-files=all"):
        raise ValueError("working tree must begin clean")
    if args.folder.resolve().is_relative_to(root):
        raise ValueError("store evidence outside the trial worktree")
    args.folder.mkdir(parents=True)
    trial = {
        "root": str(root),
        "revision": git(root, "rev-parse", "HEAD").decode().strip(),
        "question_sha256": digest(args.question),
        "author": args.author,
        "model": args.model,
        "task": args.task,
        "platform": args.platform,
        "upstream": args.upstream,
        "sequence": args.sequence,
        "host": host(),
    }
    write_json(args.folder / "trial.json", trial)
    append(args.folder, {"kind": "stage", "stage": STAGES[0]})


def state(folder):
    if (folder / "result.json").exists():
        raise ValueError("trial is already closed")
    trial = load(folder)
    root = Path(trial["root"])
    if git(root, "rev-parse", "HEAD").decode().strip() != trial["revision"]:
        raise ValueError("trial revision changed; use worktree edits or reset to the starting commit")
    events = read_events(folder)
    stages = [event for event in events if event["kind"] == "stage"]
    return root, events, stages[-1]["stage"]


def run(args, root, events, stage):
    if not args.argv:
        raise ValueError("an argv list is required")
    argv = args.argv[1:] if args.argv[0] == "--" else args.argv
    if not argv:
        raise ValueError("an argv list is required")
    if args.role == "oracle" and stage not in ("implement", "repair"):
        raise ValueError("oracle runs belong in implementation or repair")
    folder = args.folder / f"run-{len(events):04d}"
    before = snapshot(root, args.folder, folder.name + "-before") if args.role in ("oracle", "fault") else None
    append(args.folder, {"kind": "command", "stage": stage, "role": args.role, "argv": argv})
    row = measure(argv, root, folder, args.timeout)
    if before is not None:
        after = snapshot(root, args.folder, folder.name + "-after")
        row["diff_sha256"] = before
        if before != after:
            row.update(ok=False, error="oracle modified the measured worktree")
    write_json(folder / "result.json", row)
    append(args.folder, {
        "kind": "feedback", "stage": stage, "role": args.role, **row,
        "evidence": folder.name,
    })
    for channel in ("stdout", "stderr"):
        path = folder / channel
        if path.exists():
            with path.open("r", errors="replace") as stream:
                print(stream.read(), end="")
    return 0 if row["ok"] else 1


def save_diff(root, folder, stem):
    tracked = git(root, "diff", "--binary", "HEAD", "--")
    untracked = git(root, "ls-files", "--others", "--exclude-standard", "-z").split(b"\0")
    with (folder / f"{stem}.diff").open("wb") as stream:
        stream.write(tracked)
        for name in filter(None, untracked):
            result = subprocess.run(
                ["git", "diff", "--no-index", "--binary", "--", "/dev/null", os.fsdecode(name)],
                cwd=root, capture_output=True, check=False,
            )
            if result.returncode != 1:
                raise ValueError(f"cannot capture untracked edit: {os.fsdecode(name)}")
            stream.write(result.stdout)
    tracked_names = git(root, "diff", "--no-renames", "--name-only", "-z", "HEAD", "--")
    return sorted(os.fsdecode(path) for path in set(tracked_names.split(b"\0") + untracked) if path)


def advance(args, root, events, stage):
    index = STAGES.index(stage)
    if index + 1 >= len(STAGES) or args.stage != STAGES[index + 1]:
        raise ValueError("stages must follow the registered order")
    if stage == "implement":
        expected = snapshot(root, args.folder, "implementation")
        if not latest_pass(events, "implement", expected):
            raise ValueError("run the frozen oracle successfully on the current edits before injecting a defect")
    append(args.folder, {"kind": "stage", "stage": args.stage})


def passes(events, stage):
    return [
        row for row in events if row["kind"] == "feedback" and row["stage"] == stage
        and row["role"] == "oracle" and row["ok"]
    ]


def snapshot(root, folder, stem):
    save_diff(root, folder, stem)
    return digest(folder / f"{stem}.diff")


def latest_pass(events, stage, expected):
    attempts = [
        row for row in events if row["kind"] == "feedback" and row["stage"] == stage
        and row["role"] == "oracle"
    ]
    return bool(
        expected and attempts and attempts[-1]["ok"]
        and attempts[-1].get("diff_sha256") == expected
    )


def validate_trial(events, implementation_sha, final_sha, outcome, upstream=False):
    stages = [row["stage"] for row in events if row["kind"] == "stage"]
    if stages != list(STAGES) or outcome.get("status") != "pass":
        return False
    if not latest_pass(events, "implement", implementation_sha) or not latest_pass(events, "repair", final_sha):
        return False
    warm = [row for row in events if row["kind"] == "feedback" and row["role"] == "warm"]
    if len(warm) < 21 or any(not row["ok"] for row in warm):
        return False
    timings = phase_measurements(events)
    if timings != outcome.get("stage_seconds", {}):
        return False
    if not all(type(timings.get(stage)) in (int, float) and timings[stage] >= 0 for stage in STAGES):
        return False
    repeats = outcome.get("duplicate_fact_count")
    if not (type(repeats) is int and repeats >= 0):
        return False
    if upstream:
        return True
    reads = [row for row in events if row["kind"] == "internal-read"]
    return (
        repeats == 0 and set(outcome.get("attested", [])) == set(ATTESTATIONS)
        and not any(row.get("scheduler", False) for row in reads)
    )


def phase_measurements(events):
    boundaries = {row["stage"]: row["monotonic_ns"] for row in events if row["kind"] == "stage"}
    durations = {}
    for previous, following in zip(STAGES, STAGES[1:]):
        if following in boundaries:
            durations[previous] = (boundaries[following] - boundaries[previous]) / 1e9
    succeeded = passes(events, "implement")
    if succeeded:
        durations["implement"] = (succeeded[0]["monotonic_ns"] - boundaries["implement"]) / 1e9
    faults = [
        row for row in events if row["kind"] == "feedback" and row["role"] == "fault"
        and row["stage"] == "repair" and not row["ok"] and not row.get("timed_out")
        and row.get("returncode", 0) > 0 and row.get("diff_sha256")
    ]
    if faults:
        repair = next((
            row for row in passes(events, "repair")
            if row["monotonic_ns"] > faults[0]["monotonic_ns"]
            and row.get("diff_sha256") != faults[0]["diff_sha256"]
        ), None)
        if repair:
            durations["repair"] = (repair["monotonic_ns"] - faults[0]["monotonic_ns"]) / 1e9
    return durations


def close(args, root, events, stage):
    changed = save_diff(root, args.folder, "final")
    final_sha = digest(args.folder / "final.diff")
    initial = args.folder / "implementation.diff"
    implementation_sha = digest(initial) if initial.exists() else None
    trial = load(args.folder)
    durations = phase_measurements(events)
    feedback = [
        row["elapsed_ns"] for row in events
        if row["kind"] == "feedback" and row["role"] == "warm" and row["ok"]
    ]
    internal_reads = [row for row in events if row["kind"] == "internal-read"]
    outcome = {
        "active_stage": stage,
        "recorded_at": now(),
        "status": args.status,
        "stage_seconds": durations,
        "anomaly": args.anomaly,
        "changed_files": changed,
        "duplicate_fact_count": args.duplicate_facts,
        "attested": sorted(set(args.attest)),
        "internal_source_reads": internal_reads,
        "manual_steps": [row for row in events if row["kind"] == "step"],
        "warm_feedback_samples": len(feedback),
        "warm_feedback_p95_ms": rank(feedback, 95) / 1e6 if feedback else None,
        "command_failures": sum(row["kind"] == "feedback" and not row["ok"] for row in events),
    }
    outcome["complete"] = validate_trial(
        events, implementation_sha, final_sha, outcome, trial["upstream"]
    )
    outcome["evidence"] = {
        name: digest(args.folder / name)
        for name in ("trial.json", "events.jsonl", "implementation.diff", "final.diff")
        if (args.folder / name).exists()
    }
    write_json(args.folder / "result.json", outcome)
    return 0 if outcome["complete"] else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    begin = commands.add_parser("start")
    begin.add_argument("--root", type=Path, required=True)
    begin.add_argument("--question", type=Path, required=True)
    for name in ("author", "model", "task", "platform"):
        begin.add_argument("--" + name, required=True)
    begin.add_argument("--sequence", type=int, choices=(1, 2), required=True)
    begin.add_argument("--upstream", action="store_true")
    commands.add_parser("stage").add_argument("stage", choices=STAGES)
    perform = commands.add_parser("run")
    perform.add_argument("--timeout", type=float, default=120)
    perform.add_argument("--role", choices=("ordinary", "oracle", "fault", "warm"), default="ordinary")
    perform.add_argument("argv", nargs=argparse.REMAINDER)
    read = commands.add_parser("internal-read")
    read.add_argument("path")
    read.add_argument("--scheduler", action="store_true")
    commands.add_parser("step").add_argument("description")
    end = commands.add_parser("close")
    end.add_argument("--status", choices=("pass", "fail", "blocked"), required=True)
    end.add_argument("--anomaly", default="")
    end.add_argument("--duplicate-facts", type=int)
    end.add_argument("--attest", choices=ATTESTATIONS, action="append", default=[])
    args = parser.parse_args()
    if args.command == "start":
        start(args)
        return 0
    root, events, stage = state(args.folder)
    if args.command == "run":
        return run(args, root, events, stage)
    if args.command == "stage":
        advance(args, root, events, stage)
    elif args.command == "close":
        return close(args, root, events, stage)
    elif args.command == "internal-read":
        append(args.folder, {
            "kind": "internal-read", "stage": stage, "path": args.path, "scheduler": args.scheduler,
        })
    elif args.command == "step":
        append(args.folder, {"kind": "step", "stage": stage, "description": args.description})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
