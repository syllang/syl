"""Exercise predicate mutations through the actual locked downstream installer."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


HERE = Path(__file__).resolve().parents[2] / "profiles/c"


def mutate(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"expected one occurrence of {old}")
    return text.replace(old, new)


def run(lab, tmp, name, host, transformations, expected, external=False):
    top = host.lower() + ".syl"
    binding = HERE / "bindings" / top
    original = lab / "extensions/fx.syl" if external else binding
    text = original.read_text()
    for before, after in transformations:
        text = mutate(text, before, after)
    if external:
        # The consumer and installed sources stay read-only. Stage a separate
        # candidate package and let the normal installer build its own lock.
        sandbox = tmp / name
        for item in ("cores/inorder/v0.syl", "cores/inorder/prefix.syl",
                     "packages/mul/killable_mul_lo.syl", "extensions/fx.syl"):
            (sandbox / item).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(lab / item, sandbox / item)
        lab = sandbox
        edited = lab / "extensions/fx.syl"
    else:
        binding = tmp / (name + "_test.syl")
        edited = binding
    edited.write_text(text)
    build = tmp / f"{name}-build"
    result = subprocess.run(
        [sys.executable, "-IB", HERE / "install.py", "--lab", lab,
         "--out", build, "--profile", host, "--binding", binding],
        text=True, capture_output=True, timeout=120,
    )
    if expected is None:
        assert result.returncode == 0 and (build / "assembly.json").exists(), result.stderr
    else:
        assert result.returncode and "E_MIDDLE_INVALID_ASSEMBLY" in result.stderr, result
        assert expected in result.stderr and str(edited) in result.stderr, result.stderr
        assert not (build / "assembly.json").exists()
        if "overlap" in expected:
            assert "other predicate" in result.stderr and result.stderr.count("registered here") == 2
        if "selector tag" in expected:
            assert "first selector tag" in result.stderr
    print(host, name, expected or "accepted", flush=True)


def check(lab, tmp):
    run(lab, tmp, "shared", "V0", [], None)
    run(lab, tmp, "provider", "V0", [("0x0000100b", "0x0000000b")], "overlap", True)
    run(lab, tmp, "rewire", "V0", [("is_freeze(insn0)", "is_add4(insn0)")], "overlap")
    run(lab, tmp, "uncovered", "V0", [("is_freeze(insn0)", "0")], "expected 5 runtime")
    run(lab, tmp, "bypass", "V0", [("is_freeze(insn0)", "not is_add4(insn0)")],
        "direct predicate")
    for name, value, error in [
        ("other_input", "0x0000100b", "overlap"),
        ("host_reserved", "0x00000033", "overlap"),
        ("distinct", "0x0000300b", None),
    ]:
        predicate = f"map alt(w: UInt<32>) -> Bit = (w and 0xfe00707f) eq {value}"
        run(lab, tmp, name, "V0", [
            ("@assembly()", predicate + "\n@assembly()"),
            ("is_add4(insn1)", "alt(insn1)"),
        ], error)
    run(lab, tmp, "selector", "P0", [("p_freeze(w) => 2", "p_add4(w) => 2")], "overlap")
    run(lab, tmp, "tag", "P0", [("p_freeze(w) => 2", "p_freeze(w) => 1")],
        "duplicate selector tag")
    run(lab, tmp, "reserved", "P0", [("0xfc008000", "0x00100000")], "overlap")
    run(lab, tmp, "restored", "P0", [], None)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, default=HERE.parents[1])
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as path:
        check(args.lab.resolve(), Path(path))
