"""Run project regression gates in a clean checkout and retain per-step evidence."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import time
import tomllib


ROOT = Path(__file__).resolve().parents[3]
BASE = "0296e999fab1fe3707815d49e243b5d4b457bf2b"
GROUPS = ("source", "preflight", "msrv", "quality", "hardware", "bindings", "toolchain")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def source_checks(head):
    # Use the checked-out policy, including the new downstream scope.
    sys.path.insert(0, str(ROOT / "scripts"))
    import validate_commit_scope as scope
    policy = scope.load_policy(ROOT)
    commits = git("rev-list", "--reverse", f"{BASE}..{head}").splitlines()
    failures = []
    for commit in commits:
        print("checking", commit, flush=True)
        try:
            scope.validate_commit(policy, commit)
        except scope.ValidationError as error:
            print(*error.lines, sep="\n")
            failures.append(commit)
        if subprocess.call(["git", "diff", "--check", commit + "^", commit], cwd=ROOT):
            failures.append(commit)
    require(commits and not failures, f"commit validation failed {failures}")
    subprocess.run(["git", "diff", "--check", BASE, head], cwd=ROOT, check=True)
    print(f"validated {len(commits)} commits")


def plan(groups):
    minimum = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["rust-version"]
    if minimum.count(".") == 1:
        minimum += ".0"
    commands = {
        "source": [
            ("scope", ["python3", "-IB", "cpu-lab/tools/release/gates.py", "source-check"]),
            ("release-tests", ["python3", "-IB", "cpu-lab/tests/release/gates_test.py"]),
        ],
        "preflight": [
            ("tools", ["python3", "-B", "scripts/hardware_gate.py", "--pinned", "--preflight"]),
        ],
        "msrv": [
            ("minimum", ["cargo", "+" + minimum, "check", "--locked", "--workspace",
                         "--all-targets", "--all-features"]),
        ],
        "quality": [
            ("quality", ["bash", "scripts/quality_gate.sh"]),
        ],
        "hardware": [
            ("hardware", ["python3", "-B", "scripts/hardware_gate.py", "--pinned"]),
        ],
        "bindings": [
            ("sdk", ["python3", "-B", "scripts/test_bindings.py", "--formal"]),
            ("interop", ["python3", "-IB", "tests/bindings/interop_test.py",
                         "--sylc", "target/debug/sylc"]),
        ],
        "toolchain": [
            ("node", ["node", "--version"]),
            ("npm", ["npm", "--version"]),
            ("pack", ["python3", "-B", "scripts/package_toolchain.py"]),
            ("offline", ["python3", "-B", "scripts/package_toolchain.py",
                         "--offline", "--output", "target/offline-dist"]),
            ("compare", ["git", "diff", "--exit-code", "--no-index", "--",
                         "target/dist", "target/offline-dist"]),
            ("install", ["python3", "-B", "tests/toolchain_install_test.py", "target/offline-dist"]),
        ],
    }
    return [step for group in groups for step in commands[group]] + [
        ("tracked", ["git", "diff", "--exit-code", "HEAD"]),
    ]


def clean(head):
    require(git("rev-parse", "HEAD") == head, "checkout changed")
    require(not git("status", "--porcelain"), "checkout has pending changes")


def run(out, groups, head):
    require(not out.is_relative_to(ROOT), "choose an output directory outside the checkout")
    clean(head)
    if "toolchain" in groups:
        for name in ("dist", "offline-dist"):
            path = ROOT / "target" / name
            require(not path.exists() and not path.is_symlink(), f"need a fresh checkout for {path}")
    out.mkdir(parents=True)
    env = os.environ.copy()
    # Do not accidentally qualify an earlier compiler named by the caller.
    for key in ("SYLC", "SYL_LSP", "CPU_LAB", "CARGO_BUILD_TARGET"):
        env.pop(key, None)
    env.update(QUALITY_GATE_DIFF_BASE=BASE, CARGO_TARGET_DIR=str(ROOT / "target"),
               PYTHONDONTWRITEBYTECODE="1", CARGO_TERM_COLOR="never")
    steps = []
    report = {"base": BASE, "head": head, "groups": list(groups), "steps": steps}
    for name, argv in plan(groups):
        print(name, shlex.join(argv), flush=True)
        log = out / (name + ".log")
        start = time.monotonic()
        with log.open("x") as f:
            print("$", shlex.join(argv), file=f, flush=True)
            try:
                result = subprocess.call(argv, cwd=ROOT, env=env, stdout=f, stderr=subprocess.STDOUT)
            except OSError as exc:
                print(exc, file=f)
                result = 127
        steps.append({"step": name, "argv": argv, "exit": result,
                      "seconds": round(time.monotonic() - start, 3), "sha256": digest(log)})
        tmp = out / "results.new"
        tmp.write_text(json.dumps(report, indent=2) + "\n")
        tmp.replace(out / "results.json")
        require(result == 0, f"{name} failed ({result}), see {log}")
    clean(head)


def verify(out, groups, head):
    data = json.loads((out / "results.json").read_text())
    require(data["base"] == BASE and data["head"] == head, "different revision")
    require(data["groups"] == list(groups), "different gate selection")
    expected = plan(groups)
    require(len(data["steps"]) == len(expected), "incomplete run")
    for (name, argv), step in zip(expected, data["steps"], strict=True):
        require((step["step"], step["argv"]) == (name, argv), f"unexpected command for {name}")
        require(type(step["exit"]) is int and step["exit"] == 0, f"{name} failed")
        log = out / (name + ".log")
        require(not log.is_symlink() and digest(log) == step["sha256"], f"changed log {name}")
    print("Verified", head, *groups)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("run", "verify", "source-check"))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--group", choices=GROUPS, action="append")
    args = parser.parse_args()
    head = git("rev-parse", "HEAD")
    subprocess.run(["git", "merge-base", "--is-ancestor", BASE, head], cwd=ROOT, check=True)
    if args.action == "source-check":
        source_checks(head)
        return
    if not args.out:
        parser.error("--out is required")
    groups = tuple(dict.fromkeys(args.group or GROUPS))
    out = args.out.resolve()
    if args.action == "run":
        run(out, groups, head)
    verify(out, groups, head)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, TypeError, subprocess.CalledProcessError) as exc:
        raise SystemExit(f"gate error: {exc}") from None
