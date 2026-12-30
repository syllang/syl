"""Long RTL differential runs for CPU lab hosts. See README.md."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import random
import shutil
import statistics
import struct
import subprocess
import sys
import time

LAB = Path(__file__).resolve().parents[2]
TOOLS = LAB / "tools" / "long"
sys.path.insert(0, str(TOOLS))
from native import make_adapter, crosscheck
sys.path.insert(0, str(Path(__file__).resolve().parent))
from replay_test import native_replay, oracle, verify

PROFILES = {
    "single": ("V0", "inorder", ["RF=0", "DUAL=false", "LATENCY=1"]),
    "dual": ("V0", "inorder", ["RF=1", "DUAL=true", "LATENCY=3"]),
    "ooo": ("P0", "ooo", ["RF=0", "LATENCY=3"]),
    "v11-single": ("V11", "inorder", ["RF=0", "DUAL=false", "LATENCY=1"]),
    "v11-dual": ("V11", "inorder", ["RF=1", "DUAL=true", "LATE=true", "LATENCY=3"]),
    "ooo-p": ("P", "ooo", ["RF=1", "GEN_BITS=30", "LATENCY=3"]),
    "ooo-wrap": ("P", "ooo", ["RF=0", "GEN_BITS=1", "LATENCY=3"]),
    "ooo-sync": ("P0", "ooo", ["RF=1", "LATENCY=3"]),
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(file, payload):
    file.write_text(json.dumps(payload, indent=2) + "\n")


def generate(folder, ooo, count, seed):
    # Start with a dependency chain and two independent writers. Exercise
    # immediate boundaries, repeated destinations, x0, and divide by zero.
    rng = random.Random(seed)
    first = [0x02800c01, 0x02801002, 0x001c0823, 0x00100464] if ooo else [
        0x00300093, 0x00400113, 0x022081b3, 0x00118233]
    ops = ([0x02800000]*12 + [0x00100000]*8 + [0x001c0000]*4 +
           [0xfc000000]*5 + [0xfc010000, 0xfc018000, 0xfc008000]) if ooo else (
        [0x13]*12 + [0x33, 0x40000033]*4 + [0x02000033]*4 +
        [0xb]*5 + [0x200b, 0x0200200b, 0x100b])
    with (folder / "image.bin").open("wb") as f:
        for index in range(count):
            bits = rng.getrandbits(32)
            rd, a, b = bits & 31, bits >> 5 & 31, bits >> 10 & 31
            op = (31, 30, 29, 28, 0, 0)[index-4] if 4 <= index < 10 else bits >> 27
            if op < 12:
                b = {8: 0x800, 9: 0x7ff}.get(index, bits >> 15 & 4095)
            elif index == 4:
                b = 0
            word = ops[op] | (rd | a << 5 | b << 10 if ooo else rd << 7 | a << 15 | b << 20)
            f.write(struct.pack("<I", first[index] if index < 4 else word))


def build(args, profile, root):
    top, core, params = PROFILES[profile]
    source = root / "src"
    shutil.copytree(args.binding, source, ignore=shutil.ignore_patterns("__pycache__"))
    # copytree preserves permissions of a read-only installed SDK. Make
    # only the new staging directories writable, leaving files untouched.
    for folder, _, _ in os.walk(source):
        path = Path(folder)
        path.chmod(path.stat().st_mode | 0o700)
    for name in ("cores", "extensions", "packages"):
        # Generated bindings may include a copy of the common hardware.
        # Refuse a stale host or package instead of silently replacing it.
        for item in (args.lab / name).rglob("*.syl"):
            saved = source / item.relative_to(args.lab)
            if saved.exists() and digest(saved) != digest(item):
                raise ValueError(f"conflicting source in candidate: {saved}")
            if not saved.exists():
                saved.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(item, saved)
    target = source / "cores" / core / (top.lower() + ".syl")
    options = ["--package-root", source, target, "--top", top]
    for p in params:
        options.extend(["--param", p])
    rtl = root / "rtl"
    cmd = [args.sylc, "sim", *options, "--interactive"]
    start = time.monotonic()
    with (root / "build.log").open("w") as log:
        def run(argv, cwd):
            print(*argv, file=log, flush=True)
            subprocess.run(argv, cwd=cwd, stdout=log, stderr=subprocess.STDOUT, check=True)
        run([args.sylc, "build", *options, "--out-dir", rtl, "--source-map", root / "map.json"], root)
        ports = make_adapter(cmd, top, root)
        flags = "-I" + str(root) + (" -DOOO" if profile.startswith("ooo") else "")
        if top == "P":
            flags += " -DP_HOST"
            if profile == "ooo-wrap":
                flags += " -DSHORT_TAG"
        if top == "V11":
            flags += " -DV11_HOST"
        run(["verilator", "--cc", "--exe", "--build", "-j", "2", "--trace", "--assert",
             "-Wno-fatal", "--top-module", top, "-f", "filelist.f", "-CFLAGS", flags,
             "--prefix", "V" + top, TOOLS / "driver.cpp", "-o", root / "run"], rtl)
    save(root / "configuration.json", dict(
        profile=profile, top=top, params=params, build_seconds=time.monotonic()-start,
        verilator=subprocess.check_output(["verilator", "--version"], text=True).strip(),
        sylc=subprocess.check_output([args.sylc, "--version"], text=True).strip(),
        sources={str(f.relative_to(root)): digest(f) for f in source.rglob("*.syl")},
        rtl={f.name: digest(f) for f in rtl.glob("*.sv")},
        harness={f.name: digest(f) for f in [TOOLS/"driver.cpp", TOOLS/"reference.hpp",
                                             TOOLS/"native.py", Path(__file__).with_name("replay_test.py"),
                                             Path(__file__)]}))
    return cmd, ports


def invoke(folder, profile, seed, mode, fault="none", start=0):
    binary = folder.parents[1 if mode == "replay" else 0] / "run"
    result = subprocess.run([binary, str(seed), mode, fault, str(start), profile],
                            cwd=folder, stdout=subprocess.PIPE, text=True, timeout=600)
    if result.returncode == 1 and (folder / "first.json").exists():
        return None
    result.check_returncode()
    return json.loads(result.stdout)


def replay(folder):
    manifest = verify(folder)
    first = json.loads((folder / "first.json").read_text())
    output = folder / "replay"
    output.mkdir()
    for name in ("image.bin", "inputs.bin"):
        shutil.copyfile(folder / name, output / name)
    result = invoke(output, manifest["profile"], manifest["seed"], "replay",
                    manifest["fault"], max(0, first["cycle"] - 32))
    if result is not None or json.loads((output / "first.json").read_text()) != first:
        raise RuntimeError("failure did not reproduce")
    return first


def run_case(folder, profile, count, seed, mode="batch", fault="none", image=None):
    folder.mkdir()
    if image:
        shutil.copyfile(image, folder / "image.bin")
    else:
        generate(folder, profile.startswith("ooo"), count, seed)
    result = invoke(folder, profile, seed, mode, fault)
    paths = ["image.bin", "inputs.bin", "retire.bin", "../run", "../configuration.json",
             "../map.json", "../native.json"]
    if mode == "cross":
        paths.append("ports.txt")
    save(folder / "run.json", dict(seed=seed, profile=profile, requested=count, fault=fault,
                                  sha256={n: digest(folder / n) for n in paths}))
    if result is None:
        first = replay(folder)
        if fault == "none":
            raise RuntimeError(first)
        if first["field"] != {"flip": "data", "drop-tail": "tail-timeout"}[fault]:
            raise RuntimeError(first)
        return first
    if fault != "none":
        raise RuntimeError(f"missed {fault}")
    result.update(input_bytes=(folder / "inputs.bin").stat().st_size,
                  event_bytes=(folder / "retire.bin").stat().st_size)
    if result["event_bytes"] != 10 * count or result["input_bytes"] != result["cycles"]:
        raise RuntimeError("truncated event or input tape")
    if result["retired"] != count or not result["drained"]:
        raise RuntimeError(result)
    save(folder / "stats.json", result)
    return result


def suite(args, profile):
    root = args.out / profile
    root.mkdir()
    cmd, ports = build(args, profile, root)
    folder = root / "cross"
    run_case(folder, profile, 96, args.seed, "cross")
    checks = crosscheck(cmd, folder, ports)
    checks["oracle"] = oracle(folder, verify(folder))
    try:
        crosscheck(cmd, folder, ports, inject_x=True)
    except ValueError as error:
        if not isinstance(error.args[0], dict) or error.args[0].get("native") != "x":
            raise
        (folder / "native-first.json").rename(folder / "injected-x.json")
    else:
        raise RuntimeError("unknown accepted by crosscheck")
    for fault in ("flip", "drop-tail"):
        run_case(root / fault, profile, 11, args.seed, fault=fault)
        save(root / fault / "protocol.json", native_replay(root / fault, args.sylc))
    for size in (1, 2):
        run_case(root / f"tail-{size}", profile, size, args.seed)
    rows = []
    for i in range(args.runs):
        folder = root / f"run-{i}"
        image = root / "run-0" / "image.bin" if i else None
        result = run_case(folder, profile, args.count, args.seed, image=image)
        meta = verify(folder)
        tapes = [meta["sha256"][name] for name in ("inputs.bin", "retire.bin")]
        if i == 0:
            baseline = tapes
            save(folder / "oracle.json", oracle(folder, meta))
        elif tapes != baseline:
            raise RuntimeError("non-deterministic replay")
        print(profile, i, result, flush=True)
        if args.count >= 1_000_000 and not profile.endswith("single") and result["double_accept"] == 0:
            raise RuntimeError("missing dual dispatch")
        if args.count >= 1_000_000 and profile.startswith("ooo") and result["double_retire"] == 0:
            raise RuntimeError("missing dual retirement")
        rows.append(result)
    metrics = {}
    for field in ("seconds", "cycles_per_second", "retired_per_second", "peak_rss_kib"):
        values = sorted(r[field] for r in rows)
        metrics[field] = dict(p50=statistics.median(values), p95=values[math.ceil(.95*len(rows))-1])
    save(root / "summary.json", dict(profile=profile, cross=checks, metrics=metrics, rows=rows))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--lab", type=Path, default=LAB)
    p.add_argument("--binding", type=Path)
    p.add_argument("--sylc", default=os.environ.get("SYLC", "sylc"))
    p.add_argument("--profile", choices=[*PROFILES, "all"], default="all")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--count", type=int, default=1_000_000)
    p.add_argument("--seed", type=int, default=17)
    p.add_argument("--runs", type=int, default=7)
    args = p.parse_args()
    if not 1 <= args.count <= 0x3fffffff or args.runs < 1 or not 0 <= args.seed <= 0xffffffff:
        p.error("invalid count, runs or seed")
    sys.path.insert(0, str(args.lab.resolve() / "tests"))
    args.out = args.out.resolve()
    args.out.mkdir(parents=True)
    args.binding = args.binding or args.lab / "manual"
    args.sylc = str(Path(shutil.which(args.sylc) or args.sylc).resolve())
    for profile in PROFILES if args.profile == "all" else [args.profile]:
        suite(args, profile)


if __name__ == "__main__":
    main()
