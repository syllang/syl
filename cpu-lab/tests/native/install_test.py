"""End-to-end C smoke matrix with installed instances and their emitted RTL."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


HERE = Path(__file__).resolve().parent
INSTALL = HERE.parents[1] / "profiles/c/install.py"
CASES = [
    ("D", {}),
    ("D", {"N": 3, "RR": False, "L": 3}),
    ("V0", {}),
    ("V0", {"LATENCY": 3, "ADD1": False, "RF": 1}),
    ("P0", {}),
    ("P0", {"LATENCY": 3}),
]


def run_case(args, case, profile, params):
    from copy_bus import copy_driver, validate_dma
    from processor import cpu_driver, reference, validate_cpu
    from sim import native, replay_sv

    compiler = os.environ.get("SYLC", "sylc")
    root = args.out / f"{case}-{profile}"
    install = [sys.executable, "-IB", INSTALL, "--lab", args.lab, "--profile", profile]
    for key, value in params.items():
        install.extend(["--param", f"{key}={str(value).lower()}"])
    subprocess.run([*install, "--out", root], check=True)
    record = root / "assembly.json"
    data = json.loads(record.read_text())
    instance = data["instance"]
    assert instance["mode"] == "concrete" and instance["schema_version"] == 1
    assert all(item["sha256"] for item in instance["inputs"])
    assert any(item["kind"] == "dependency_lock" for item in instance["inputs"])
    config = {k: int(v) if isinstance(v, str) else v for k, v in instance["parameters"].items()}
    assert all(config[k] == v for k, v in params.items())
    for item in data["hierarchy"]:
        for edge in item.get("assembly", []):
            for role, name in (("offer", "src"), ("request", "dst")):
                span = edge[role]
                raw = (root / span["uri"]).read_bytes()
                assert raw[span["byte_start"]:span["byte_end"]].decode() == edge[name]
    deps = set(data["dependencies"]["dependencies"])
    if profile == "D":
        assert deps == {"dma"}
        driver = copy_driver(config["N"], args.seed)
    else:
        assert deps == {"extensions", "packages"}
        driver = cpu_driver(profile)
    source = next(item["path"] for item in instance["inputs"]
                  if item.get("module") == instance["top"].rsplit(".", 1)[0])
    pins, trace = native(root, compiler, [source, "--instance", "instance.json"], driver)
    filelist = (root / "rtl/filelist.f").read_text().splitlines()
    (root / "filelist.f").write_text("".join(f"rtl/{file}\n" for file in filelist))
    rtl = replay_sv(root, instance["module"], pins, trace)
    for backend, rows in (("native", trace), ("sv", rtl)):
        if profile == "D":
            validate_dma(rows, config, args.seed)
        else:
            events = root / f"events-{backend}"
            events.mkdir()
            reference(events, profile, rows, config, args.seed, compiler)
            validate_cpu(profile, rows, config)
    print(profile, config, len(trace), "cycles passed", flush=True)
    if not params:
        replay = [*install, "--verify", record]
        subprocess.run([*replay, "--out", root.with_name(root.name + "-replay")], check=True)
        if profile == "D":
            subprocess.run([sys.executable, "-IB", HERE / "lsp_test.py", root], check=True)
            stale_checks(root, replay, compiler, source)
            edit_checks(root, install, source)


def edit_checks(root, install, source):
    original = (root / source).read_text()
    edited = root.parent / "ChangedDma.syl"
    edited.write_text(original.replace("fabric.", "copy_engine.").replace(
        "let fabric =", "let copy_engine ="))
    custom = root.with_name(root.name + "-edited")
    subprocess.run([*install, "--out", custom, "--binding", edited], check=True)
    record = json.loads((custom / "assembly.json").read_text())
    assert all(edge["src"].startswith("copy_engine.")
               for edge in record["hierarchy"][0]["assembly"])
    edited.write_text(original.replace("@assembly()",
                                       "@assembly()\n@offer(memory_address, fabric.req_data)"))
    bad = root.with_name(root.name + "-conflict")
    check = subprocess.run([*install, "--out", bad, "--binding", edited],
                           capture_output=True, text=True)
    assert check.returncode and "Traceback" not in check.stderr, check
    assert "ambiguous providers" in check.stderr and check.stderr.count(str(edited)) == 3, check
    print("persistent edit and three original diagnostic locations passed", flush=True)


def stale_checks(root, replay, compiler, source):
    for suffix, relative in [("map", "source-map.json"), ("rtl", "rtl/DmaTop.sv"),
                             ("order", "rtl/filelist.f"),
                             ("binding", source), ("dependency", "vendor/dma/dma.syl")]:
        path = root / relative
        old = path.read_bytes()
        mode = path.stat().st_mode
        try:
            path.chmod(0o644)
            if suffix == "map":
                data = json.loads(old)
                data["modules"].pop()
                path.write_text(json.dumps(data))
            else:
                path.write_bytes(old + b"\n// edit\n")
            if suffix == "dependency":
                check = subprocess.run([compiler, "deps", "check", "--offline"], cwd=root,
                                       capture_output=True, text=True)
                assert check.returncode and "lock" in check.stderr.lower(), check
            if suffix == "binding":
                check = subprocess.run([compiler, "check", source, "--instance", "instance.json"],
                                       cwd=root, capture_output=True, text=True)
                assert check.returncode and "mismatch" in check.stderr.lower(), check
            bad = root.with_name(root.name + "-stale-" + suffix)
            check = subprocess.run([*replay, "--out", bad], capture_output=True, text=True)
            assert check.returncode and "stale installed" in check.stderr, check
        finally:
            path.write_bytes(old)
            path.chmod(mode)
    print("stale input, lock, RTL and source map rejected", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=HERE.parents[1])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--profile", choices=["D", "V0", "P0"])
    parser.add_argument("--seed", type=int, default=20261230)
    args = parser.parse_args()
    args.out = args.out.resolve()
    args.lab = args.lab.resolve()
    sys.path[:0] = [str(args.lab / folder) for folder in ("tools/matrix", "tests", ".")]
    for i, (host, overrides) in enumerate(CASES):
        if args.profile in (None, host):
            run_case(args, i, host, overrides)
