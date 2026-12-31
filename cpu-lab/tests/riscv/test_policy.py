"""Exercise one native policy shared by two independently installed V1 roles."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from test_lane_check import invoke, profile
import test_v1 as v1


def main(work):
    lab = v1.LAB.resolve()
    # A working directory containing cores/ can shadow the package under test.
    os.chdir(work)
    custom = work/"custom"
    custom.mkdir()
    args = ["--lab", lab, "--bindings", custom, "--out"]
    policy = custom/"policy.syl"
    policy.write_text("const RETAIN: bool = true\n")
    invoke(*args, work/"empty", error="expected predictor.syl")
    for name in ("predictor", "source"):
        original = (v1.HERE/f"bindings/test_{name}.syl").read_text()
        update = "next known := "
        assert original.count(update) == 1
        body = original.replace(update, "if RETAIN { " + update).replace(
            "and not invalidate", "and not invalidate } else { next known := 0 }")
        (custom/f"{name}.syl").write_text("use cores.riscv.bindings.policy.RETAIN\n" + body)

    stray = custom/"other.syl"
    stray.touch()
    invoke(*args, work/"unknown", *profile(), error="other.syl")
    policy.unlink()
    policy.symlink_to(stray)
    invoke(*args, work/"link", error="regular policy.syl")
    stray.unlink()
    policy.unlink()

    def run(pkg, enabled):
        v1.LAB = pkg
        cfg = v1.params(32, True, True, True, True, True, False)
        stats = v1.check(work/f"run-{pkg.name}", cfg, 20261230,
                         architecture_only=True)
        assert bool(stats["predictions"]) == enabled and bool(stats["hits"]) == enabled, stats
        print(stats, flush=True)

    # Source-only installation permits incomplete imports. Elaboration must fail.
    broken = work/"broken"
    invoke(*args, broken)
    result = subprocess.run([v1.SYLC, "emit", "--package-root", broken,
                             broken/"cores/riscv/v1.syl", "--top", "V1",
                             "--out", work/"broken.sv"], capture_output=True, text=True)
    assert result.returncode and "policy" in result.stderr, result.stderr

    for enabled in (True, False):
        policy.write_text(f"const RETAIN: bool = {str(enabled).lower()}\n")
        pkg = work/f"pkg-{enabled}"
        invoke(*args, pkg, *(profile() if enabled else []))
        installed = pkg/"cores/riscv/bindings/policy.syl"
        assert installed.read_bytes() == policy.read_bytes()
        if enabled:
            invoke("--check-installed", pkg, *profile())
        policy.unlink()
        run(pkg, enabled)

    # Replace both consumers, leaving no policy dependency.
    for role in ("predictor", "source"):
        shutil.copyfile(lab/f"cores/riscv/bindings/{role}.syl", custom/f"{role}.syl")
    restored = work/"pkg-default"
    invoke(*args, restored)
    assert not (restored/"cores/riscv/bindings/policy.syl").exists()
    run(restored, True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        cwd = Path.cwd()
        try:
            main(Path(tmp).resolve())
        finally:
            os.chdir(cwd)
