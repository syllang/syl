"""W3 native P installation, positive execution and a negative encoding change."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys


HERE = Path(__file__).resolve().parent
PROFILE = HERE.parents[1] / "profiles/c"


def stage(root, lab):
    for path in ("cores/ooo/p.syl", "cores/ooo/base.syl", "cores/lsu/lsu.syl",
                 "packages/mul/killable_mul_lo.syl", "extensions/fx.syl"):
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(lab / path, root / path)
    profile = lab / "profiles/c" if (lab / "profiles/c").is_dir() else PROFILE
    for path in ("bindings/p0.syl", "bindings/extra.syl", "system/p.syl"):
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(profile / path, root / path)


def check_retirement(rows, words):
    # Each consumer reads a freshly completed producer. Re-encode the
    # extension as ordinary LA32R XOR for the independent ISA model.
    from oracle import Machine
    reference = Machine("la32r", [
        0x00158000 | (w & 0x7fff) if w & 0xffff8000 == 0xfc020000 else w for w in words
    ], fx=True)
    kinds = [0, 0, 6, 1, 5, 6]
    commits = 0
    for row in rows[1:]:
        pins = row["pre"]
        assert not pins["trap"]
        for lane in ("0", "1"):
            if not pins["commit" + lane]:
                continue
            event = reference.step()
            assert pins["operation" + lane] == kinds[commits]
            assert pins["retire_insn" + lane] == words[commits]
            assert pins["retire_pc" + lane] == event["pc"]
            assert [pins["rd" + lane], pins["data" + lane]] == event["gpr"]
            commits += 1
    assert commits == len(words)
    return dict(retired=commits, classes=kinds, cycles=len(rows))


def run(args):
    root = args.out.resolve()
    root.mkdir(parents=True)
    lab = args.lab.resolve()
    stage(root, lab)
    os.environ["CPU_LAB"] = str(lab)
    sys.path[:0] = [str(lab / folder) for folder in ("tests/ooo", "tools/matrix", "tests", ".")]
    from extension_test import drive
    from recovery_test import program, stimulus, verify
    from sim import native, replay_sv, command
    from pin_test import check_row

    compiler = os.environ.get("SYLC", "sylc")
    source = "system/p.syl"
    top = "PInstalled"
    options = ["--package-root", ".", source, "--top", top, "--param", "RF=1",
               "--param", "GEN_BITS=1", "--param", "LATENCY=3"]
    extra = root / "bindings/extra.syl"
    original = extra.read_text()
    try:
        for name, pattern in [("add4", "0xfc000000"), ("base", "0x00100000")]:
            extra.write_text(original.replace("0xfc020000", pattern))
            request = options if name == "base" else [
                "--package-root", ".", "cores/ooo/p.syl", "--top", "P", "--param", "RF=1"]
            result = subprocess.run([compiler, "inspect", *request, "--json"], cwd=root,
                                    text=True, capture_output=True, timeout=90)
            (root / f"{name}.log").write_text(result.stderr)
            assert result.returncode and "overlap" in result.stderr, result.stderr
            assert "extra.syl" in result.stderr
    finally:
        extra.write_text(original)
    command(root, [compiler, "instance", *options, "--out", "instance.json"])
    selected = ["--package-root", ".", source, "--instance", "instance.json"]
    report = json.loads(command(root, [compiler, "inspect", *selected, "--json"]))
    assert any(edge["src"] == "core.cmd_addr" for edge in report["hierarchy"][0]["assembly"])
    if args.recovery:
        commands = program()
        driver, checker = stimulus, verify
    else:
        commands = [0x0283fc01, 0x02800c02, 0xfc020823, 0xfc000864, 0x001c0885, 0xfc0208a6]
        driver, checker = drive, check_retirement
    ports, samples = native(root, compiler, selected, driver(commands))
    command(root, [compiler, "emit", *selected, "--out", "core.sv", "--source-map", "map.json"])
    (root / "filelist.f").write_text("core.sv\n")
    rtl = replay_sv(root, top, ports, samples)
    for backend, rows in (("cpu-ref", samples), ("Icarus", rtl)):
        for row in rows:
            check_row(row, top)
        print(backend, json.dumps(checker(rows, commands), sort_keys=True))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--lab", type=Path, default=HERE.parents[1])
    parser.add_argument("--recovery", action="store_true")
    run(parser.parse_args())
