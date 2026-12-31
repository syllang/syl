"""Edit both policies in a freshly initialized product project, outside the SDK."""
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys


def exercise(work):
    build = work / "build"
    bindings = work / "bindings"
    core = work / "cores/riscv"
    policy = work / "extensions/policy.syl"
    tests = work / "tests/privileged"

    def run(*args):
        return subprocess.check_output(args, cwd=build, text=True)

    # init must keep both examples opt-in. The two policies have distinct owners.
    defaults = {"extension.syl", "predictor.syl", "source.syl"}
    assert {p.name for p in bindings.iterdir()} == defaults
    for name in defaults:
        target = bindings / name
        assert not target.is_symlink() and target.stat().st_mode & 0o200
        assert target.read_bytes() == (core / "bindings" / name).read_bytes()
    assert not policy.is_symlink() and policy.stat().st_mode & 0o200
    assert policy.read_bytes() == (tests / "example/test_policy.syl").read_bytes()
    for name in ("predictor.syl", "source.syl", "policy.syl"):
        shutil.copyfile(work / "tests/riscv/example" / f"test_{name}", bindings / name)
    shared = bindings / "policy.syl"
    assert shared.stat().st_mode & 0o200
    sample = shared.read_text()
    assert sample.count("SHARED_BITS: nat = 4") == 1
    resized = sample.replace("SHARED_BITS: nat = 4", "SHARED_BITS: nat = 5")
    shared.write_text(resized)
    package = build / "v1"
    run(sys.executable, "-IB", core / "install.py", "--lab", work, "--bindings", bindings,
        "--out", package, "--param", "X=64", "--param", "DUAL=true", "--param", "ADD4=true")
    assert (package / "cores/riscv/bindings/policy.syl").read_bytes() == shared.read_bytes()
    run(os.environ["SYLC"], "emit", "--package-root", package, package / "cores/riscv/v1.syl",
        "--top", "V1", "--param", "X=64", "--out", "v1.sv")

    run("iverilog", "-g2012", "-s", "test_geometry", "-o", "geometry",
        "-DXLEN=64", "-DP_DEPTH=32", "-DS_DEPTH=32", work / "tests/riscv/test_geometry.sv", "v1.sv")
    print(run("vvp", "geometry"), end="")

    def simulate(name, firmware):
        trace = run(sys.executable, "-IB", tests / "test_install.py", "--lab", work,
                    "--out", name, "--firmware", tests / firmware)
        assert (build / name / "test.log").read_text() == trace
        return trace

    sample = policy.read_text()
    assert sample.count("(va >> 12) eq 6") == 1
    policy.write_text(sample.replace("(va >> 12) eq 6", "(va >> 12) eq 8"))
    trace = simulate("translation", "test_doorbell.S")
    events = [[int(v, 16) for v in row.split()[1:]]
              for row in trace.splitlines() if row.startswith("event ")]
    assert [(r[8], r[9]) for r in events if r[6]] == [(5, 0x7000), (2, 0x5c015073), (13, 0x5000)]
    shutil.copyfile(tests / "example/test_effect.syl", policy)
    check = runpy.run_path(str(tests / "test_effect.py"))["check"]
    check(simulate("effect", "example/test_effect.S"))
    assert shared.read_text() == resized
    print("Installed geometry, local translation policy and CSR events verified")


if __name__ == "__main__":
    exercise(Path(sys.argv[1]).resolve())
