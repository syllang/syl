#!/usr/bin/env python3
"""Record every raw per-trial pin delta using the public matrix auditor."""

import argparse
import importlib.util
import json
from pathlib import Path

from meter import digest, write_json


TRACES = ("native.jsonl", "rtl/sv.jsonl")


def audit(root, matrix):
    manifest = json.loads((root / "manifest.json").read_bytes())
    evidence = {}
    for case_name, case in manifest["workloads"].items():
        for index in range(1, case.get("count", 7) + 1):
            for candidate in sorted(set(case["variants"]) - {"A"}):
                group = f"{case_name}/{index:03d}-A-{candidate}"
                result = evidence[group] = {}
                for relative in TRACES:
                    paths = {
                        name: root / case_name / f"{index:03d}-{name}" / "inputs/trial" / relative
                        for name in ("A", candidate)
                    }
                    missing = sorted(name for name, path in paths.items() if not path.is_file())
                    if missing:
                        result[relative] = {"missing": missing}
                        continue
                    base, changed = (matrix.rows(paths[name]) for name in ("A", candidate))
                    differences = list(matrix.differences(base, changed))
                    result[relative] = {
                        "sha256": {name: digest(path) for name, path in paths.items()},
                        "raw_deltas": len(differences),
                        "ignored_pre_reset": sum(row.get("before_reset", False) for row in differences),
                        "inactive": sum(
                            row.get("inactive", False) and not row.get("before_reset", False)
                            for row in differences
                        ),
                        "defined": sum(
                            not (row.get("inactive", False) or row.get("before_reset", False))
                            for row in differences
                        ),
                        "differences": differences,
                    }
    complete = bool(evidence) and all(
        "missing" not in row and row["defined"] == 0
        for case in evidence.values() for row in case.values()
    )
    return {"complete": complete, "paired_samples": evidence}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--lab", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    matrix_file = args.lab.resolve() / "tests/matrix/matrix_test.py"
    spec = importlib.util.spec_from_file_location("matrix_auditor", matrix_file)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    result = audit(args.result.resolve(), module)
    result["matrix_auditor_sha256"] = digest(matrix_file)
    if args.output.exists():
        parser.error("audit output already exists")
    write_json(args.output, result)
    return 0 if result["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
