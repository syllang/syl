#!/usr/bin/env python3
"""Replay W4 scoring and publish a summary without source, diagnostics or prompts."""
import argparse
from datetime import datetime
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
from freeze import TASKS, REGISTERED, require
from meter import digest
from guard import verify_seal, check_trial


def roster(freeze):
    expected = {}
    authors = set()
    for row in freeze["schedule"]:
        task = row["task"]
        author = row["author"]
        authors.add(author)
        reference = "limi" if task == "P2" else "VexiiRiscv"
        require(task in TASKS and author != freeze["analyst"], "unexpected task or author")
        require(sorted(row["order"]) == sorted(["Syl", reference]), "incorrect platforms")
        for index, name in enumerate(row["order"], 1):
            key = task, author, name
            require(key not in expected, "duplicate scheduled trial")
            expected[key] = index
    require(len(authors) == 2 and len(expected) == 16, "expected two authors and 16 trials")
    for task in TASKS:
        require({expected[task, a, "Syl"] for a in authors} == {1, 2}, f"order for {task}")
    return expected


def audit(config, trials, out, private, contract, sha):
    require(digest(config) == sha, "wrong published freeze digest")
    locked = json.loads(config.read_bytes())
    require(locked["registration_sha256"] == REGISTERED == digest(HERE.parent / "registration.md"),
            "registration mismatch")
    for name, protocol_sha in locked["protocol"].items():
        path = HERE / name if (HERE / name).is_file() else HERE.parent / name
        require(digest(path) == protocol_sha, f"protocol drift: {name}")
    contracts = verify_seal(locked, private, contract)
    expected = roster(locked)
    out.mkdir(parents=True)
    pairs = out / "pairs.json"
    command = [sys.executable, "-B", HERE.parent / "pairs.py", "--freeze", config,
               "--gate", "W4", "--candidate", "Syl", "--reference", "VexiiRiscv",
               "--reference-for-task", "P2=limi", "--output", pairs]
    for task in TASKS:
        command.extend(["--require-task", task])
    code = subprocess.run([*command, *trials]).returncode
    if code not in (0, 1) or not pairs.is_file():
        (out / "summary.json").write_text(json.dumps({
            "measurement_complete": False, "freeze_sha256": sha,
            "problems": ["pairing failed or incomplete trial metadata"], "exit_code": code,
        }) + "\n")
        return False
    grouped = json.loads(pairs.read_bytes())
    problems = []
    roots = set()
    reduced = []
    times = {}
    for folder in trials:
        meta = json.loads((folder / "trial.json").read_bytes())
        result = json.loads((folder / "result.json").read_bytes())
        key = meta["task"], meta["author"], meta["platform"]
        root = Path(meta["root"]).resolve()
        if meta["sequence"] != expected.pop(key, None) or root in roots:
            problems.append(f"unexpected order or reused root {key}")
        roots.add(root)
        if any(meta["host"].get(k) != v for k, v in locked["machine"].items()):
            problems.append(f"environment drift {key}")
        events = [json.loads(line) for line in (folder / "events.jsonl").read_text().splitlines()]
        if not events or datetime.fromisoformat(events[0]["utc"]) <= datetime.fromisoformat(locked["frozen_utc"]):
            problems.append(f"missing or pre-freeze evidence {key}")
        else:
            times[(*key[:2], meta["sequence"])] = (events[0]["monotonic_ns"], result["recorded_at"]["monotonic_ns"])
        feedback = [e for e in events if e["kind"] == "feedback"]
        faults = [e for e in feedback if e["role"] == "fault"]
        if len(faults) != 1 or faults[0]["ok"] or faults[0].get("diff_sha256") == result["evidence"].get("implementation.diff"):
            problems.append(f"missing unique failed changed fault {key}")
        try:
            check_trial(folder, meta, result, events, locked, sha, private, contracts)
        except (OSError, ValueError, KeyError, TypeError, IndexError, AttributeError) as exc:
            # Do not publish private error text, source lines or paths.
            problems.append(f"operator evidence incomplete or inconsistent {key}")
            with (out / "restricted-review.log").open("a") as log:
                print(key, repr(exc), file=log)
        reduced.append({
            "observer": {name: digest(folder / name)
                         for name in ("preflight.json", "review.json", "observation.log")
                         if (folder / name).is_file()},
            "key": key, "order": meta["sequence"], "revision": meta["revision"],
            "status": result["status"], "evidence": result["evidence"],
            "result_sha256": digest(folder / "result.json"),
            "stages_ns": {e["stage"]: e["monotonic_ns"] for e in events if e["kind"] == "stage"},
            "feedback": [[e["stage"], e["role"], e["monotonic_ns"], e["elapsed_ns"], e["ok"],
                          e.get("diff_sha256")] for e in feedback],
            "seconds": result["stage_seconds"], "p95_ms": result["warm_feedback_p95_ms"],
            "manual_steps": len(result["manual_steps"]), "internal_reads": len(result["internal_source_reads"]),
            "duplicate_facts": result["duplicate_fact_count"], "files": len(result["changed_files"]),
        })
    for key, (start, end) in times.items():
        if end <= start or (key[2] == 2 and times.get((*key[:2], 1), (0, start))[1] >= start):
            problems.append(f"overlapping or unpaired trial {key}")
    if expected:
        problems.append(f"missing {len(expected)} trials")
    summary = {"registration_sha256": REGISTERED, "freeze_sha256": digest(config),
               "pairs_sha256": digest(pairs), "problems": problems, "trials": reduced,
               "medians": {t: row["medians"] for t, row in grouped["tasks"].items()},
               "measurement_complete": not problems and code == 0 and grouped["complete"]}
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary["measurement_complete"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--freeze", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--private", type=Path, required=True)
    parser.add_argument("--contract", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("trials", type=Path, nargs="+")
    args = parser.parse_args()
    raise SystemExit(0 if audit(args.freeze, args.trials, args.out, args.private, args.contract, args.sha256) else 1)
