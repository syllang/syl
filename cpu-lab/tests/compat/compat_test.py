"""Check pinned SDK revisions with independent copies, Cargo outputs and real compilers."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
BASE = "0296e999fab1fe3707815d49e243b5d4b457bf2b"
MULTI = "a6b011c54e658cd7c152ed665bc320e31b0f5d2c"


def require(ok, detail):
    if not ok:
        raise AssertionError(detail)


def hash_file(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def stage(repo, revision, directory):
    directory.mkdir()
    # Extract the SDK and its examples from Git. Local targets and generated files
    # may contain a different compiler or another revision's outputs.
    archive = subprocess.check_output(["git", "archive", revision, "bindings", "examples",
                                       "api", "tests/formal", "scripts/test_bindings.py"], cwd=repo)
    subprocess.run(["tar", "-xf", "-"], input=archive, cwd=directory, check=True)
    sdk = directory / "bindings"
    shutil.copyfile(HERE / "replay_test.scala", sdk / "scala/src/test/scala/syltest/replay_test.scala")
    shutil.copyfile(HERE / "replay_test.rs", sdk / "rust/tests/replay_test.rs")
    return hashlib.sha256(archive).hexdigest()


def run(out, name, argv, *, cwd, env=None, reject=None):
    print(name, flush=True)
    result = subprocess.run(argv, cwd=cwd, env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=900, text=True)
    (out / (name + ".log")).write_text(result.stdout)
    if reject:
        require(result.returncode > 0 and reject in result.stdout, result.stdout)
    elif result.returncode:
        raise AssertionError((name, result.stdout[-2048:]))
    return result.stdout


def instance(out, records, compilers):
    source = "killable_mul_lo.syl"
    run(out, "instance", [compilers["main"], "instance", source, "--top", "KillableMulLo",
                          "--param", "WIDTH=32", "--param", "LATENCY=1", "--out", "v1.json"],
        cwd=records)
    data = json.loads((records / "v1.json").read_bytes())
    require(data["schema_version"] == 1, data)
    (records / "unknown.json").write_text(json.dumps(dict(data, assembly=[])))
    data["inputs"][0]["sha256"] = "0" * 64
    (records / "stale.json").write_text(json.dumps(data))
    for name, exe in compilers.items():
        for kind, reason in (("v1", None), ("unknown", "unknown field"), ("stale", "input changed")):
            result = run(out, f"{name}-{kind}", [exe, "inspect", source, "--instance",
                         f"{kind}.json", "--json"], cwd=records, reject=reason)
            if not reason:
                report = json.loads(result)
                require(report["top"] == data["top"] and
                        report["hierarchy"][0]["parameters"] == data["parameters"], report["top"])


def test(args):
    repo = HERE.parents[2]
    out = args.out.resolve()
    out.mkdir(parents=True)
    records = out / "records"
    records.mkdir()
    compilers = dict(multiclock=args.multiclock.resolve(), main=args.main.resolve())
    if args.candidate:
        compilers["candidate"] = args.candidate.resolve()
    toolchain = {label: hash_file(path) for label, path in compilers.items()}
    require(toolchain["multiclock"] != toolchain["main"], "expected two distinct compilers")
    files = {"killable_mul_lo.syl": args.lab / "packages/mul/killable_mul_lo.syl"}
    sdk_hashes = {}
    for label, revision in (("main", BASE), ("multiclock", MULTI)):
        sdk_hashes[revision] = stage(repo, revision, out / label)
    files["fifo.syl"] = out / "main/examples/std/fifo.syl"
    require(hash_file(files["fifo.syl"]) == hash_file(out / "multiclock/examples/std/fifo.syl"),
            "dual-clock fixture changed")
    for filename, path in files.items():
        shutil.copyfile(path, records / filename)
    instance(out, records, compilers)
    environments = {}
    for label, exe in compilers.items():
        root = out / ("multiclock" if label == "multiclock" else "main")
        env = dict(os.environ, SYLC=str(exe), CARGO_NET_OFFLINE="true", COURSIER_MODE="offline",
                   SYL_RECEIPTS=str(records), SYL_GROUPS=str(int(label == "multiclock")),
                   CARGO_TARGET_DIR=str(out / ("cargo-" + label)),
                   PYTHONPATH=str(root / "bindings/python/src"),
                   JAVA_TOOL_OPTIONS="-XX:ActiveProcessorCount=2 -Xmx768m -Dsbt.offline=true")
        environments[label] = (root, env)
        run(out, label + "-sampling", [sys.executable, "-B", HERE / "session_test.py", label],
            cwd=records, env=env)
        require((records / "multiclock.jsonl").read_bytes() == (records / f"{label}.jsonl").read_bytes(),
                f"legacy recording changed under {label}")
    for label, (root, env) in environments.items():
        command = [sys.executable, "-B", "scripts/test_bindings.py"]
        if args.formal:
            command.append("--formal")
        result = run(out, label + "-sdk", command, cwd=root, env=env)
        for marker in ("Passed python, rust, scala", "test verify_python_receipts ... ok",
                       "syltest.CPUReplayTest:", "  + verify Python receipts"):
            require(marker in result, (label, marker))
        if label == "multiclock":
            require("scheduled::" in result, "missing scheduled Rust tests")
    report = dict(compiler_sha256=toolchain, git_archive_sha256=sdk_hashes, formal=args.formal,
                  input_sha256={k: hash_file(v) for k, v in files.items()},
                  records={p.name: hash_file(p) for p in sorted(records.glob("*.jsonl"))})
    (out / "passed.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--lab", type=Path, default=HERE.parents[1])
    cli.add_argument("--main", required=True, type=Path)
    cli.add_argument("--multiclock", required=True, type=Path)
    cli.add_argument("--candidate", type=Path, help="additional main-compatible compiler")
    cli.add_argument("--formal", action="store_true")
    cli.add_argument("--out", required=True, type=Path)
    test(cli.parse_args())
