"""Exercise the W3 two-source binding through rename, issue, wake and retirement."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from replay_test import LAB, Native, SYLC


def program():
    regs = [0] * 32
    words = []
    effects = []

    def emit(word, rd, value):
        regs[rd] = value & 0xffffffff
        effects.append((rd, regs[rd]))
        words.append(word | rd)

    for i, value in enumerate([-7, 13, 735], 1):
        emit(0x02800000 | ((value & 4095) << 10), i, value)
    # Reuse architectural destinations across several generations. A custom
    # instruction reads the product and a younger operation can pass it.
    for k in range(3):
        for op, rd, a, b in [
            ("mul", 4, 1, 2), ("xor", 5, 4, 3), ("xor", 6, 1, 2),
            ("xor", 1, 5, 6), ("add", 2, 1, 4), ("xor", 3, 3, 2),
        ]:
            x, y = regs[a], regs[b]
            code, value = {"xor": (0xfc020000, x ^ y), "mul": (0x001c0000, x * y),
                           "add": (0x00100000, x + y)}[op]
            emit(code | a << 5 | b << 10, rd, value)
    return words, effects


def run(folder, rf, broken):
    folder.mkdir(parents=True)
    local = folder / "bindings"
    local.mkdir()
    for name in ("p0.syl", "extra.syl"):
        shutil.copyfile(LAB / "manual/bindings" / name, local / name)
    if broken:
        extra = local / "extra.syl"
        text = extra.read_text()
        assert text.count("lhs xor rhs") == 1
        extra.write_text(text.replace("lhs xor rhs", "lhs or rhs"))
    args = ["--package-root", folder, "--package-root", LAB, LAB / "cores/ooo/p.syl",
            "--top", "P", "--param", f"RF={rf}", "--param", "LATENCY=3"]
    subprocess.run([SYLC, "emit", *args, "--out", "design.sv", "--source-map", "map.json"],
                   cwd=folder, timeout=120, check=True)
    words, effects = program()
    tokens = {}
    issued, ready = set(), set()
    sent = retired = 0
    with Native(folder, "P", args) as sim:
        sim.tick(rst=1)
        # An adjacent custom operation must not allocate a ROB slot.
        assert not sim.tick(valid0=1, insn0=0xfc028001)["ready0"]
        for cycle in range(160):
            pins = dict(cmd_ready=1, advance=1)
            for i in range(2):
                index = sent + i
                if index < len(words):
                    pins.update({f"valid{i}": 1, f"pc{i}": 4*index, f"insn{i}": words[index]})
            y = sim.tick(**pins)
            assert not (y["trap"] or y["redirect"] or y["cmd_valid"]), (cycle, y)
            for i in range(2):
                if pins.get(f"valid{i}") and y[f"ready{i}"]:
                    token = y[f"token{i}"]
                    assert token not in tokens
                    tokens[token] = sent
                    sent += 1
            if y["issue"]:
                token = y["issue_tag"]
                assert token in tokens and token not in issued
                issued.add(token)
            assert y["wake"] == y["wb"]
            if y["wb"]:
                token = y["wb_tag"]
                assert token in issued and token not in ready
                ready.add(token)
                index = tokens[token]
                if effects[index][1] != y["wb_value"]:
                    assert broken and words[index] & 0xffff8000 == 0xfc020000
                    print("caught wrong operator at writeback", cycle, index)
                    return
            for i in range(2):
                if y[f"commit{i}"]:
                    token = y[f"tag{i}"]
                    assert token in ready and tokens[token] == retired
                    assert (y[f"rd{i}"], y[f"data{i}"]) == effects[retired]
                    assert y[f"retire_pc{i}"] == 4*retired and y[f"retire_insn{i}"] == words[retired]
                    retired += 1
            if retired == len(words) and y["empty"]:
                break
        assert not broken and retired == sent == len(ready) == len(words) and y["empty"]
    sim.replay()
    print("P RF", rf, "retired", retired, "at cycle", cycle)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    out = parser.parse_args().out.resolve()
    if not __debug__:
        raise RuntimeError("Checks require Python assertions")
    for rf in (0, 1):
        run(out / f"rf{rf}", rf, False)
    run(out / "operator-fault", 0, True)
