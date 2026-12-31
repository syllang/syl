"""Prepare a single FIR stream and check real engines on explicitly allocated CPUs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys

import reference
import tree

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "threads"))
from run import seed_dependencies


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--depth", type=int, choices=(2, 5), required=True)
    parser.add_argument("--cpus", required=True, help="one CPU for functional, 2/8 for pilot")
    parser.add_argument("--cache", type=Path, help="private same-source Cargo dependency cache")
    parser.add_argument("--pilot", action="store_true", help="include paired-thread profiles and warmups")
    a = parser.parse_args()
    cpus = list(map(int, a.cpus.split(",")))
    groups = (1, 2) if a.depth == 2 else (1, 2, 4, 8)
    if len(cpus) != (groups[-1] if a.pilot else 1) or not set(cpus) <= os.sched_getaffinity(0):
        parser.error("wrong number of allocated CPUs or unavailable CPU")
    topology = [Path(f"/sys/devices/system/cpu/cpu{i}/topology/thread_siblings_list")
                .read_text().strip() for i in cpus]
    if len(set(topology)) != len(cpus) or sys.byteorder != "little":
        parser.error("need distinct physical cores and little endian")
    source = tree.identity()
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=tree.ROOT):
        parser.error("use a clean checkout")
    out = a.out.resolve()
    if out.is_relative_to(tree.ROOT):
        parser.error("place output outside checkout")
    out.mkdir()
    target = out / "target"
    jit = target / "release/examples/t10_fir"
    env = dict(os.environ, CARGO_BUILD_JOBS="1", CARGO_TARGET_DIR=str(target),
               CARGO_INCREMENTAL="0", CARGO_NET_OFFLINE="true")
    source.update(depth=a.depth, cpus=cpus, topology=topology, pilot=a.pilot,
                  rustflags=env.get("RUSTFLAGS"), cache=str(a.cache) if a.cache else None)
    (out / "meta.json").write_text(json.dumps(source, indent=2))

    def run(tag, args, cwd=out, n=1, timeout=30):
        cmd = ["taskset", "-c", ",".join(map(str, cpus[:n])), *map(str, args)]
        log = out / f"{tag}.log"
        with (out / "commands.jsonl").open("a") as events, log.open("xb") as f:
            print(json.dumps(dict(tag=tag, argv=cmd, cwd=str(cwd))), file=events, flush=True)
            with subprocess.Popen(cmd, cwd=cwd, env=env, stdout=f, stderr=subprocess.STDOUT,
                                  start_new_session=True) as process:
                try:
                    status = process.wait(timeout)
                except BaseException:
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    print(json.dumps(dict(tag=tag, status=process.wait(), aborted=True)), file=events)
                    raise
            print(json.dumps(dict(tag=tag, status=status)), file=events)
            if status:
                raise subprocess.CalledProcessError(status, cmd)
        return log

    # Forward an outer wall-clock limit through the same child cleanup path.
    def terminate(signum, _frame):
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, terminate)
    for tool in ("rustc", "cargo", "verilator", "c++"):
        run(tool, [tool, "--version"], tree.ROOT)
    # Both schedules are functional diagnostics. Neither runs formal pairs.
    seed_dependencies(a.cache, out, True, run)
    run("build", ["cargo", "build", "--offline", "--release", "--locked", "-vv",
                  "-p", "syl_sim", "--example", "t10_fir"], tree.ROOT, timeout=240)
    count = 128 if a.depth == 2 else 4096
    cases = {"stream": reference.stimulus(count), "stress": reference.stimulus(128, True)}
    for case, words in cases.items():
        (out / f"{case}.bin").write_bytes(reference.packed(words))
    artifacts = [jit, *(out / f"{case}.bin" for case in cases)]
    rows = []
    digests = {}
    warnings = {}

    def sample(tag, cmd, threads, backend, mode, case, blocks=1):
        work = out / tag
        work.mkdir()
        row = json.loads(run(tag, cmd, work, threads).read_text())
        words = cases[case]
        if (row["backend"], row["mode"], row["threads"], row["cycles"]) != (
                backend, mode, threads, len(words)):
            raise ValueError(f"engine identity mismatch {tag}")
        if backend == "cpu-jit":
            owned = [b for w in row["workers"] for b in w["blocks"]]
            if ([b["block"] for b in owned] != list(range(blocks))
                    or any(b["commits"] != len(words) or b["code_bytes"] <= 0 for b in owned)):
                raise ValueError(f"commit or native code mismatch {tag}")
        if mode == "profile":
            reference.check_barriers(work, row["workers"], len(words))
        if mode in ("raw", "detail"):
            paths = ([work / "rtl.bin"] if backend == "verilator"
                     else [work / f"part{k}.bin" for k in range(blocks)])
            counts = reference.check(paths, a.depth, words, mode == "detail")
            if case == "stream" and counts != [count >> a.depth] * (1 << a.depth):
                raise ValueError("unexpected number of valid leaves")
            row.update(valid=counts)
        if digests.setdefault(case, row["digest"]) != row["digest"]:
            raise ValueError(f"digest mismatch {tag}")
        row.update(tag=tag, case=case, cpus=cpus[:threads],
                   observed_words=len(words) * (1 << a.depth))
        if backend == "cpu-jit":
            spans = tree.spans(a.depth, blocks)
            cuts = sum(i // 2 not in span for span in spans for i in span) - 1
            row.update(cut_edges=cuts, link_payload_bytes=2 * cuts * len(words),
                       duplicated_coefficient_selects=3 * (blocks-1))
        rows.append(row)

    for debug in (True, False):
        prefix = "detail" if debug else "raw"
        root = out / prefix
        root.mkdir()
        parts = {}
        for n in groups:
            folder = root / str(n)
            tree.generate(folder, a.depth, n, debug)
            parts[n] = [folder / f"part{i}.syl" for i in range(n)]
            artifacts.extend([*parts[n], folder / "layout.json"])
        rtl, driver = root / "tree.sv", root / "driver.cpp"
        run(f"{prefix}-emit", [jit, "emit", *parts[1], rtl])
        driver.write_text(tree.driver(a.depth, debug))
        artifacts.extend([rtl, driver])
        for n in groups:
            if n == 1 or a.pilot:
                work = root / str(n)
                flags = f"-O3 -march=native -std=c++17 -DFIR_THREADS={n}"
                run(f"{prefix}-{n}-rtl", ["verilator", "-O3", "-Wno-fatal", "-CFLAGS", flags,
                    "--threads", n, "--assert", "--x-initial", 0, "--x-assign", 0, "--cc",
                    "--exe", "--top-module", "FirTree", rtl, driver], work, timeout=90)
                log = (out / f"{prefix}-{n}-rtl.log").read_text()
                warnings[f"{prefix}-{n}"] = [s for s in log.splitlines() if "%Warning" in s]
                obj = work / "obj_dir"
                run(f"{prefix}-{n}-make", ["make", "-j1", "-f", "VFirTree.mk",
                    "OPT_FAST=-O3"], obj, timeout=90)
                vl = obj / "VFirTree"
                artifacts.append(vl)
                for case in cases:
                    sample(f"{prefix}-{n}-vl-{case}", [vl, prefix, out / f"{case}.bin"],
                           n, "verilator", prefix, case)
            for case in cases:
                for schedule in (["parallel", "serial"] if n > 1 else ["parallel"]):
                    sample(f"{prefix}-{n}-{schedule}-{case}",
                           [jit, prefix, schedule, a.depth, out / f"{case}.bin", *parts[n]],
                           n if schedule == "parallel" else 1, "cpu-jit", prefix, case, n)
            if a.pilot and not debug:
                for mode in ("profile", "hot"):
                    sample(f"{mode}-{n}-jit", [jit, mode, "parallel", a.depth,
                           out / "stream.bin", *parts[n]], n, "cpu-jit", mode, "stream", n)
                if n > 1:
                    sample(f"hot-{n}-serial", [jit, "hot", "serial", a.depth,
                           out / "stream.bin", *parts[n]], 1, "cpu-jit", "hot", "stream", n)
                sample(f"hot-{n}-vl", [vl, "hot", out / "stream.bin"], n, "verilator", "hot", "stream")
    report = dict(samples=rows, warnings=warnings, artifacts={str(p.relative_to(out)): sha(p) for p in artifacts})
    (out / "report.json").write_text(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
