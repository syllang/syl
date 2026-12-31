"""T10 only. Build in a new private output directory after scheduling."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import time

from ring import compare, source, spans

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
from measure_stats import paired


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def seed_dependencies(cache, out, pilot, run):
    """Only clone Cargo dependency state. All examples and models start absent."""
    if cache is None:
        return
    if not pilot:
        raise ValueError("cache seeding requires --pilot")
    cache = cache.resolve(strict=True)
    if out.resolve().is_relative_to(cache):
        raise ValueError("output must be separate from dependency cache")
    release = cache / "release"
    sources = [release / name for name in (".fingerprint", "build", "deps")]
    if release.is_symlink() or any(p.is_symlink() or not p.is_dir() for p in sources):
        raise ValueError("expected a private Cargo release cache")
    target = out / "target"
    target.mkdir()
    dest = target / "release"
    dest.mkdir()
    run("seed-dependencies", ["cp", "-a", "--reflink=always", "--", *sources, dest])


def core_ids(ids):
    if len(ids) != 8 or not set(ids) <= os.sched_getaffinity(0):
        raise ValueError("provide eight available CPUs")
    topology = [Path(f"/sys/devices/system/cpu/cpu{i}/topology/thread_siblings_list")
                .read_text().strip() for i in ids]
    if len(set(topology)) != len(ids):
        raise ValueError("SMT siblings or repeated CPU")
    return topology


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpus", required=True)
    parser.add_argument("--tiles", type=int, required=True)
    parser.add_argument("--depth", type=int, required=True)
    parser.add_argument("--cycles", type=int, required=True)
    parser.add_argument("--pilot", action="store_true")
    parser.add_argument("--pilot-target", type=Path,
                        help="reflink private Cargo dependencies for a functional pilot only")
    a = parser.parse_args()
    if a.pilot_target and (not a.pilot or not a.pilot_target.is_dir()):
        parser.error("--pilot-target requires --pilot and an existing private target")
    ids = list(map(int, a.cpus.split(",")))
    topology = core_ids(ids)
    if sys.byteorder != "little" or a.depth < 1 or a.tiles < 8 or a.cycles < a.tiles + 5:
        parser.error("need little endian, positive depth, >=8 tiles and one full ring after reset")
    out = a.output.resolve()
    out.mkdir()
    target = out / "target"
    jit = target / "release/examples/t10_threads"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0")

    def run(label, args, cwd=out, threads=1):
        cmd = ["taskset", "-c", ",".join(map(str, ids[:threads])), *map(str, args)]
        log = out / (label + ".log")
        begin = time.monotonic_ns()
        with log.open("xb") as f:
            p = subprocess.run(cmd, cwd=cwd, env=env, stdout=f, stderr=subprocess.STDOUT)
        row = dict(label=label, cwd=str(cwd), argv=cmd, status=p.returncode,
                   wall_ns=time.monotonic_ns() - begin)
        with (out / "commands.jsonl").open("a") as f:
            print(json.dumps(row), file=f)
        p.check_returncode()
        return log

    meta = dict(platform=platform.platform(), cpus=ids, siblings=topology,
                cycles=a.cycles, tiles=a.tiles, depth=a.depth, pilot=a.pilot,
                cargo_target=str(target), rustflags=env.get("RUSTFLAGS"),
                dependency_cache=str(a.pilot_target.resolve()) if a.pilot_target else None,
                lock_sha256=sha(ROOT / "Cargo.lock"),
                example_sha256=sha(ROOT / "crates/syl_sim/examples/t10_threads.rs"))
    for key, cmd in [("sha", ["git", "rev-parse", "HEAD"]),
                     ("status", ["git", "status", "--porcelain"]),
                     ("rust", ["rustc", "-Vv"]), ("verilator", ["verilator", "--version"]),
                     ("cxx", ["c++", "--version"])]:
        meta[key] = run(key, cmd, ROOT).read_text().strip()
    if meta["status"]:
        raise ValueError("use a clean integration checkout and external output")
    (out / "meta.json").write_text(json.dumps(meta, indent=2))
    seed_dependencies(a.pilot_target, out, a.pilot, run)
    run("build", ["cargo", "build", "--locked", "--offline", "--release", "-vv",
                  "-p", "syl_sim", "--example", "t10_threads"], ROOT)
    dut = out / "ring.syl"
    dut.write_text(source(a.tiles, a.depth, range(a.tiles)))
    rtl = out / "ring.sv"
    run("emit", [jit, "emit", dut, rtl])
    harness = out / "driver.cpp"
    ports = ", ".join(f"d.tx{i}" for i in range(a.tiles))
    harness.write_text((HERE / "harness.cpp").read_text().replace("TX_PORTS", ports))

    digest = None
    reference = None
    for n in (1, 2, 4, 8):
        work = out / str(n)
        work.mkdir()
        parts = []
        for i, span in enumerate(spans(a.tiles, n)):
            path = work / f"part{i}.syl"
            path.write_text(source(a.tiles, a.depth, span))
            parts.append(path)
        flags = f"-O3 -march=native -std=c++17 -DT10_WORKERS={n} -DT10_TILES={a.tiles}"
        run(f"rtl-{n}", ["verilator", "-Wno-fatal", "-O3", "-CFLAGS", flags, "--assert", "--threads", n,
                         "--x-initial", "0", "--x-assign", "0", "--cc", "--exe",
                         "--top-module", "Ring", rtl, harness], work)
        obj = work / "obj_dir"
        run(f"make-{n}", ["make", "-f", "VRing.mk", "OPT_FAST=-O3"], obj)
        vl = obj / "VRing"
        artifacts = {str(p.relative_to(out)): dict(sha256=sha(p), bytes=p.stat().st_size)
                     for p in [jit, vl, harness, rtl, dut, *parts]}

        def sample(engine, mode, tag):
            nonlocal digest
            cmd = ([jit, mode, a.cycles, a.tiles, *parts] if engine == "cpu-jit"
                   else [vl, mode, a.cycles])
            log = run(f"{n}-{tag}-{engine}", cmd, work, n)
            row = json.loads(log.read_text())
            if digest is None:
                digest = row["digest"]
            if (row["backend"], row["threads"], row["cycles"]) != (
                    engine, n, a.cycles) or row["hot_ns"] <= 0 or (
                    mode != "detail" and row["digest"] != digest):
                raise ValueError(f"invalid sample {log}")
            row.update(mode=mode, sample_id=log.stem, observed_words=a.tiles * a.cycles)
            return row

        engines = ["verilator", "cpu-jit"]
        detail = {k: sample(k, "detail", "detail") for k in engines}
        if reference is None:
            reference = work / "rtl.bin"
        else:
            compare(reference, [work / "rtl.bin"], a.cycles, a.tiles)
        compare(reference, [work / f"part{i}.bin" for i in range(n)], a.cycles, a.tiles)
        if any(row["digest"] != digest for row in detail.values()):
            raise ValueError("digest mismatch despite identical detail traces")
        profile = sample("cpu-jit", "profile", "profile")
        warmup = {k: sample(k, "hot", "warmup") for k in engines}
        pairs = []
        analysis = None
        if not a.pilot:
            for i in range(13):
                order = engines[::-1] if i % 2 else engines
                pairs.append({k: sample(k, "hot", f"pair{i}") for k in order})
                if len(pairs) in (7, 13):
                    analysis = paired(pairs, *engines)
                    if not analysis["uncertain"]:
                        break
        result = dict(threads=n, cpus=ids[:n], artifacts=artifacts,
                      unoptthreads="UNOPTTHREADS" in (out / f"rtl-{n}.log").read_text(),
                      duplicated_fanout_assignments=(n - 1) * a.depth,
                      duplicated_fanout_evaluations=(n - 1) * a.depth * a.cycles,
                      link_payload_bytes=8 * n * a.cycles if n > 1 else 0,
                      detail=detail, profile=profile, warmup=warmup, pairs=pairs,
                      analysis=analysis)
        (work / "report.json").write_text(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
