"""A changed extension encoding must follow its remaining installation."""
import json
import sys
from pathlib import Path
import subprocess
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from assembly_test import ASSEMBLY, SYLC, install, run


def exercise(out, rv, words):
    with subprocess.Popen([SYLC, "sim", "--interactive", "--package-root", "src",
                           "--instance", "instance.json", "src/top.syl"], cwd=out,
                          text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as sim:
        ports = json.loads(sim.stdout.readline())["ports"]
        defaults = {p["name"]: "0" for p in ports if p["direction"] == "in" and not p["clock"]}

        def step(**kwargs):
            print(json.dumps(dict(op="step", **kwargs)), file=sim.stdin, flush=True)
            reply = json.loads(sim.stdout.readline())
            assert reply["ok"], reply
            return reply["values"]

        step(drive=defaults | {"rst": "1"}, clocks=["clk"])
        admitted = 0
        results = []
        for _ in range(60):
            drive = defaults.copy()
            if rv:
                drive.update(wb_ready="1")
                read = ["take0", "retire", "rd", "data", "trap"]
            else:
                drive.update(advance="1")
                read = ["ready0", "commit0", "rd0", "data0", "commit1", "rd1", "data1"]
            if admitted < len(words):
                drive.update(pc0=format(4 * admitted, "b"), insn0=format(words[admitted], "b"))
                drive["v0" if rv else "valid0"] = "1"
            outputs = step(drive=drive, read=read)
            if admitted < len(words) and outputs[read[0]] == "1":
                admitted += 1
            if rv:
                if outputs["retire"] == "1":
                    assert outputs["trap"] == "0", outputs
                    results.append((int(outputs["rd"], 2), int(outputs["data"], 2)))
            else:
                for n in ("0", "1"):
                    if outputs["commit" + n] == "1":
                        results.append((int(outputs["rd" + n], 2), int(outputs["data" + n], 2)))
            step(clocks=["clk"])
            if len(results) >= len(words):
                break
        sim.stdin.close()
        assert results == [(1, 255), (2, 1), (3, 0)], results


def test_decode(root, profiles, rv):
    host = "v0" if rv else "p0"
    profile = profiles / (host + ".profile")
    pkg = profiles / ("rv.pkg" if rv else "la.pkg")
    out = root / ("recode-" + host)
    old = "0000000b" if rv else "fc000000"
    new = "0000002b" if rv else "fc020000"
    reserved = "00000033" if rv else "00100000"
    original = pkg.read_text()
    selected = profile.read_text()
    profile.write_text("".join(line for line in selected.splitlines(True)
                               if not line.startswith("install low ")))
    pkg.write_text(original.replace(old, reserved))
    error = run(ASSEMBLY, "build", profile, out, failure="overlapping decode")
    assert pkg.name in error and ("prefix.syl" if rv else "base.syl") in error
    pkg.write_text(original.replace(old, new))
    run(ASSEMBLY, "lock", profile)
    run(ASSEMBLY, "build", profile, out)
    words = ([0x0ff00093, 0x00100113, int(new, 16) | 0x00208180] if rv else
             [0x0283fc01, 0x02800402, int(new, 16) | 0x823])
    exercise(out, rv, words)
    profile.write_text("".join(line for line in selected.splitlines(True)
                               if "ADD4" not in line))
    run(ASSEMBLY, "build", profile, out, failure="missing installation")
    pkg.write_text("".join(line for line in original.splitlines(True) if "ADD4" not in line))
    run(ASSEMBLY, "lock", profile)
    run(ASSEMBLY, "build", profile, out)
    assert "add4(" not in (out / "src/bindings" / (host + ".syl")).read_text()
    profile.write_text(selected)
    pkg.write_text(original)
    run(ASSEMBLY, "lock", profile)
    print(host, "reserved decode, remapped early1 retirement and physical deletion passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        profiles = install(root)
        original = {p: p.read_bytes() for p in profiles.iterdir() if p.is_file()}
        run(ASSEMBLY, "rename", profiles / "v0.profile", root / "invalid",
            "mul.pipe", "mul.slow", failure="shared package")
        assert all(path.read_bytes() == contents for path, contents in original.items())
        for rv in (True, False):
            test_decode(root, profiles, rv)
