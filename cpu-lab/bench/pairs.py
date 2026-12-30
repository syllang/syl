#!/usr/bin/env python3
"""Summarize independently recorded and sealed paired developer trials."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
from statistics import median

from meter import digest, write_json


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


def pair_rows(groups, candidate, references, default_reference):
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
            if not result["complete"]:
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
    groups = index(args.trials)
    pairs = pair_rows(groups, args.candidate, references, args.reference)
    threshold = 1.25 if args.gate == "W4" else None
    result = summarize(pairs, args.candidate, references, args.reference, set(args.require_task), threshold)
    write_json(args.output, result)
    return 0 if result["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
