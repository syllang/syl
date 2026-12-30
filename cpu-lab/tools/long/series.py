"""Repeat matched out-of-context routes serially with rotating start order."""
import argparse
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

ROUTE = Path(__file__).with_name("route.py")


def stats(rows):
    def distribution(key):
        data = sorted(row[key] for row in rows)
        return dict(p50=statistics.median(data), p95=data[math.ceil(.95*len(data))-1])
    if not rows:
        return {}
    fields = ("wall_seconds", "peak_rss_kib", "preparation_seconds",
                                        "implementation_seconds", "setup_slack_ns", "lut", "ff",
                                        "bram", "dsp", "estimated_setup_mips")
    if rows[0]["backend"] == "ecp5":
        fields += ("synthesis_seconds", "place_route_seconds")
    return {k: distribution(k) for k in fields}


def trial(source, dest, backend):
    load = os.getloadavg()
    start = time.monotonic()
    command = [sys.executable, "-IB", ROUTE, source, "--out", dest, "--backend", backend]
    with dest.with_suffix(".log").open("x") as log:
        with subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT) as child:
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
    elapsed = time.monotonic()-start
    if child.returncode not in (0, 2) or not (dest/"result.json").is_file():
        raise RuntimeError(f"implementation failed in {dest}")
    row = json.loads((dest/"result.json").read_text())
    if row.get("retired", 0) < 1_000_000:
        raise ValueError(f"missing million-instruction run for {source}")
    row.update(kernel=os.uname().release, affinity=sorted(os.sched_getaffinity(0)), load=load,
               wall_seconds=elapsed, peak_rss_kib=usage.ru_maxrss,
               timing_ok=child.returncode == 0, path=dest.name)
    return row


def summarize(rows):
    # One backend, seed, clock, toolchain and device. All jobs within a given
    # profile must also share the exact RTL, image and cycle count.
    by_profile = {}
    shared = ("backend", "device", "clock_sha256", "version", "yosys", "seed")
    for row in rows:
        if (any(row[k] != rows[0][k] for k in shared)
                or any(row.get(k) != rows[0].get(k) for k in ("tools_sha256", "pnr_seed"))):
            raise ValueError("incompatible route settings")
        bucket = by_profile.setdefault(row["profile"], [])
        if bucket and any(row.get(k) != bucket[0].get(k)
                          for k in ("rtl", "params", "image", "cycles", "build_sha256", "prepare_sha256")):
            raise ValueError("profile changed across trials")
        bucket.append(row)
    if not by_profile or len({len(group) for group in by_profile.values()}) != 1:
        raise ValueError("missing or unbalanced samples")
    return dict(measured_per_profile=len(next(iter(by_profile.values()))),
                all_timing_ok=all(r["timing_ok"] for r in rows),
                hold_checked=all(r["hold_checked"] for r in rows),
                failures={name: sum(not r["timing_ok"] for r in group)
                          for name, group in by_profile.items()},
                metrics={name: stats([r for r in group if r["timing_ok"]])
                         for name, group in by_profile.items()},
                rows=rows)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("profiles", type=Path, nargs="+")
    parser.add_argument("--backend", choices=["vivado", "ecp5"], required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--calibrate", action="store_true")
    args = parser.parse_args()
    entries = args.profiles
    names = [json.loads((p/"configuration.json").read_text())["profile"] for p in entries]
    if len(names) != len(set(names)):
        parser.error("supply distinct long-test profiles")
    if not args.calibrate:
        for name, entry in zip(names, entries):
            data = json.loads((entry/"summary.json").read_text())
            if data["profile"] != name or len(data["rows"]) != 7:
                parser.error(f"expected seven simulation trials in {entry}")
            baseline = json.loads((entry/"run-0"/"run.json").read_text())
            for index, row in enumerate(data["rows"]):
                folder = entry / f"run-{index}"
                meta = json.loads((folder/"run.json").read_text())
                if (meta != baseline or meta["seed"] != 2026 or meta["profile"] != name
                        or meta["fault"] != "none"
                        or row != json.loads((folder/"stats.json").read_text())
                        or row["retired"] != meta["requested"] or row["retired"] < 1_000_000
                        or not row["drained"] or row["unmatched"] or row["launch_checked_ns"] <= 0):
                    parser.error(f"invalid simulation trial in {folder}")
    args.out.mkdir(parents=True)
    rows = []
    with (args.out/"samples.jsonl").open("x") as samples:
        for number in range(1 if args.calibrate else 7):
            for slot in range(len(entries)):
                idx = (number+slot) % len(entries)
                dest = args.out / f"round-{number}-slot-{slot}"
                row = trial(entries[idx], dest, args.backend)
                print(json.dumps(row), file=samples, flush=True)
                rows.append(row)
    report = summarize(rows)
    report["calibration"] = args.calibrate
    (args.out/"summary.json").write_text(json.dumps(report, indent=2)+"\n")
    if not report["all_timing_ok"]:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
