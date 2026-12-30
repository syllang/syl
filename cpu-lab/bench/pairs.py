#!/usr/bin/env python3
"""Summarize independently recorded and sealed paired developer trials."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
from statistics import median

from dx import read_events, validate_trial
from meter import digest, rank, write_json



def review_trial(folder, meta, result):
    expected = ("trial.json", "events.jsonl", "implementation.diff", "final.diff")
    if any(not (folder / name).is_file() for name in expected):
        return False
    evidence = {name: digest(folder / name) for name in expected}
    if evidence != result.get("evidence"):
        return False
    events = read_events(folder)
    stamps = [row["monotonic_ns"] for row in events]
    if any(type(stamp) is not int or stamp < 0 for stamp in stamps) or stamps != sorted(stamps):
        return False
    if not validate_trial(
        events, evidence["implementation.diff"], evidence["final.diff"], result, meta.get("upstream")
    ):
        return False
    warm = [row["elapsed_ns"] for row in events if row["kind"] == "feedback" and row["role"] == "warm"]
    if result.get("warm_feedback_samples") != len(warm) or result.get("warm_feedback_p95_ms") != rank(warm, 95) / 1e6:
        return False
    seen = set()
    for row in events:
        if row["kind"] != "feedback":
            continue
        name = row.get("evidence", "")
        if not name.startswith("run-") or not name[4:].isascii() or not name[4:].isdigit() or name in seen:
            return False
        seen.add(name)
        capture = folder / name
        if not (capture / "result.json").is_file():
            return False
        stats = json.loads((capture / "result.json").read_bytes())
        if any(row.get(key) != value for key, value in stats.items()) or stats.get("ok") != row["ok"]:
            return False
        for channel in ("stdout", "stderr"):
            artifact = capture / channel
            if not artifact.is_file() or digest(artifact) != stats.get(channel + "_sha256"):
                return False
        if row["role"] in ("oracle", "fault"):
            patch = folder / (name + "-before.diff")
            after = folder / (name + "-after.diff")
            if not patch.is_file() or not after.is_file():
                return False
            if digest(patch) != row.get("diff_sha256") or digest(after) != digest(patch):
                return False
    return True


def check_identity(meta, freeze):
    expected = freeze["platforms"][meta["platform"]]
    return (
        meta["model"] == freeze["model"]
        and meta["revision"] == expected.get("task_revisions", {}).get(meta["task"], expected["revision"])
        and meta.get("upstream") == expected["upstream"]
        and meta["question_sha256"] == freeze["questions"][meta["task"]]
        and meta["host"]["tools"] == expected["tools"]
    )

def index(paths):
    grouped = defaultdict(dict)
    for folder in paths:
        meta = json.loads((folder / "trial.json").read_bytes())
        result = json.loads((folder / "result.json").read_bytes())
        key = meta["task"], meta["author"]
        platform = meta["platform"]
        if platform in grouped[key]:
            raise ValueError(f"duplicate trial for {key} on {platform}")
        grouped[key][platform] = (meta, result, folder)
    return grouped


def pair_rows(groups, candidate, references, default_reference, freeze):
    pairs = defaultdict(list)
    for (task, author), platforms in sorted(groups.items()):
        reference = references.get(task, default_reference)
        row = {"author": author, "problems": [], "platforms": {}}
        for name in (candidate, reference):
            if name not in platforms:
                row["problems"].append(f"missing trial on {name}")
                continue
            meta, result, path = platforms[name]
            row["platforms"][name] = {
                "sequence": meta["sequence"],
                "revision": meta["revision"],
                "model": meta["model"],
                "status": result["status"],
                "metrics": result["stage_seconds"],
                "internal_reads": len(result["internal_source_reads"]),
                "changed_files": result["changed_files"],
                "duplicate_facts": result["duplicate_fact_count"],
                "manual_steps": len(result["manual_steps"]),
                "warm_feedback_p95_ms": result["warm_feedback_p95_ms"],
                "command_failures": result["command_failures"],
                "result_sha256": digest(path / "result.json"),
                "events_sha256": digest(path / "events.jsonl"),
            }
            if not check_identity(meta, freeze):
                row["problems"].append(f"trial differs from frozen question, revision, model or tools on {name}")
            try:
                valid = review_trial(path, meta, result)
            except (KeyError, OSError, TypeError, ValueError):
                valid = False
            if not valid:
                row["problems"].append(f"incomplete evidence on {name}")
        if candidate in platforms and reference in platforms:
            left, right = (platforms[name][0] for name in (candidate, reference))
            for key in ("question_sha256", "model"):
                if left[key] != right[key]:
                    row["problems"].append(f"mismatched {key}")
            if {left["sequence"], right["sequence"]} != {1, 2}:
                row["problems"].append("paired platforms require different sequence positions")
        pairs[task].append(row)
    return pairs


def summarize(pairs, candidate, references, default_reference, required, threshold):
    tasks_by_author = defaultdict(set)
    tasks = {}
    for task, rows in sorted(pairs.items()):
        reference = references.get(task, default_reference)
        good = [row for row in rows if not row["problems"]]
        for row in good:
            tasks_by_author[row["author"]].add(task)
        complete = [row for row in good if len(row["platforms"]) == 2]
        orders = {row["platforms"][candidate]["sequence"] for row in complete}
        medians = {}
        if complete:
            for phase in ("implement", "repair"):
                timings = {
                    name: median(row["platforms"][name]["metrics"][phase] for row in complete)
                    for name in (candidate, reference)
                }
                basis = timings[reference]
                medians[phase] = {
                    "seconds": timings,
                    "ratio": timings[candidate] / basis if basis > 0 else None,
                }
        meets_ratios = all(
            item["ratio"] is not None and (threshold is None or item["ratio"] <= threshold)
            for item in medians.values()
        )
        tasks[task] = {
            "reference": reference,
            "trials": rows,
            "medians": medians,
            "complete": len(complete) >= 2 and len(complete) == len(rows)
            and orders == {1, 2} and (threshold is None or meets_ratios),
        }
    eligible = sorted(author for author, completed in tasks_by_author.items() if len(completed) >= 3)
    return {
        "candidate": candidate,
        "default_reference": default_reference,
        "threshold": threshold,
        "eligible_authors": eligible,
        "required_tasks": sorted(required),
        "tasks": tasks,
        "complete": bool(
            len(eligible) >= 2 and required <= tasks.keys()
            and all(row["complete"] for row in tasks.values())
        ),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--reference", required=True)
    parser.add_argument("--reference-for-task", metavar="TASK=PLATFORM", action="append", default=[])
    parser.add_argument("--require-task", action="append", required=True)
    parser.add_argument("--gate", choices=("W2", "W4"), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--freeze", type=Path, required=True)
    parser.add_argument("trials", type=Path, nargs="+")
    args = parser.parse_args()
    references = {}
    for item in args.reference_for_task:
        task, separator, platform = item.partition("=")
        if not separator or not task or not platform or task in references:
            parser.error("each --reference-for-task must uniquely specify TASK=PLATFORM")
        references[task] = platform
    if args.candidate in {args.reference, *references.values()}:
        parser.error("candidate and reference cannot be the same platform")
    freeze = json.loads(args.freeze.read_bytes())
    required_tasks = set(args.require_task)
    if not required_tasks <= freeze["questions"].keys() or len(required_tasks) < 3:
        parser.error("supply at least three required tasks from the frozen question set")
    platforms = freeze["platforms"]
    selected_references = {references.get(task, args.reference) for task in required_tasks}
    if args.gate == "W4" and (
        not {"P2", "V1", "V2", "PRIV"} <= required_tasks
        or args.candidate in {"A", "B", "C"} or platforms[args.candidate]["upstream"]
        or any(name in {"A", "B", "C"} or not platforms[name]["upstream"] for name in selected_references)
        or any(
            platforms[references.get(task, args.reference)].get("family") != family
            for task, family in (("P2", "limi"), ("V1", "VexiiRiscv"), ("V2", "VexiiRiscv"), ("PRIV", "VexiiRiscv"))
        )
    ):
        parser.error("W4 requires P2, V1, V2 and PRIV paired against their frozen upstream profiles")
    if args.gate == "W2" and (
        {args.candidate, *selected_references} != {"B", "C"}
        or any(platforms[name]["upstream"] for name in ("B", "C"))
    ):
        parser.error("W2 requires paired B and C trial platforms")
    groups = index(args.trials)
    if any(task not in freeze["questions"] for task, _ in groups):
        parser.error("unexpected task outside the freeze")
    pairs = pair_rows(groups, args.candidate, references, args.reference, freeze)
    threshold = 1.25 if args.gate == "W4" else None
    result = summarize(pairs, args.candidate, references, args.reference, required_tasks, threshold)
    result["freeze_sha256"] = digest(args.freeze)
    write_json(args.output, result)
    return 0 if result["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
