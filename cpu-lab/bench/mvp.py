"""Check unchanged Syl MVP memory, cold emit latency and scale fixtures."""

import argparse
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path[:0] = [str(HERE), str(ROOT / "scripts")]
import compare_performance as perf
import meter


def assess(records):
    session = records["SESSION"]
    metrics = {
        "rss_kib": session["four_snapshot_rss_kb"],
        "hwm_kib": session["four_snapshot_hwm_kb"],
    }
    budgets = {"rss_kib": 40_000, "hwm_kib": 40_000}
    for stage, record in (("hwir", session), ("emit", records["EMIT"])):
        times = record[f"cold_mvp_{stage}_us"]["samples_ns"]
        if len(times) != 7 or not all(type(t) is int and t > 0 for t in times):
            raise ValueError(f"invalid cold MVP {stage} samples")
        for percentile, limit in ((50, 31_000_000), (95, 42_000_000)):
            name = f"{stage}_p{percentile}_ns"
            metrics[name] = perf.rank(times, percentile)
            budgets[name] = limit
    if not all(type(v) is int and v > 0 for v in metrics.values()):
        raise ValueError("invalid MVP counters")
    return {"observed": metrics, "misses": [k for k, v in metrics.items() if v > budgets[k]]}


def sample(binaries, workspace, folder, scale):
    folder.mkdir()
    output = []
    result = {"trials": {}, "ok": False}
    for name, path in binaries.items():
        selection = perf.TESTS[name] if scale else perf.TESTS[name][:1]
        argv = [str(path), "--ignored", "--exact", "--nocapture", "--test-threads=1", *selection]
        run = folder / name
        trial = meter.measure(argv, workspace, run, 180, perf.environment(workspace))
        result["trials"][name] = trial
        if trial["ok"]:
            output.append((run / "stdout").read_text())
    try:
        data = perf.parse_tests("\n".join(output), mvp_only=not scale)
        result.update(assess(data))
        result["ok"] = not result["misses"] and all(t["ok"] for t in result["trials"].values())
    except (ValueError, KeyError, TypeError) as error:
        result["error"] = str(error)
    meter.write_json(folder / "result.json", result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--emit", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    workspace = out / "workspace"
    binaries = {"syl_session": args.session.resolve(strict=True), "query_perf_test": args.emit.resolve(strict=True)}
    meter.write_json(out / "lock.json", {
        "inputs": perf.copy_inputs(ROOT, workspace),
        "host": meter.host(), "seed": 2026, "registration": meter.digest(HERE / "registration.md"),
        "revision": perf.git("rev-parse", "HEAD").decode().strip(),
        "tools": {k: {"path": str(v), "sha256": meter.digest(v)} for k, v in binaries.items()},
        "harness": {k: meter.digest(ROOT / k) for k in (*perf.HARNESS, "scripts/compare_performance.py",
                                                        "cpu-lab/bench/mvp.py", "cpu-lab/bench/meter.py")},
    })
    rows = []
    for index in range(7):
        row = sample(binaries, workspace, out / f"round-{index + 1}", index == 0)
        rows.append({k: v for k, v in row.items() if k != "trials"})
        meter.write_json(out / "summary.json", rows)
        print(index + 1, rows[-1], flush=True)
    return 0 if all(row["ok"] for row in rows) else 1


if __name__ == "__main__":
    raise SystemExit(main())
