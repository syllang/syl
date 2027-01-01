"""Replay a package-level native assembly, including rejected configurations."""

from hashlib import sha256
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
SYLC = shutil.which(os.environ.get("SYLC", "sylc"))
SEED = 20261230


def compiler(folder, command, *options, failure=None):
    args = [SYLC, command, "root_test.syl", "--package-root", ".", "--top", "Pair", *options]
    p = subprocess.run(args, cwd=folder, text=True, capture_output=True, timeout=30)
    if failure:
        assert p.returncode and failure in p.stderr, (failure, p.stderr)
        assert "E_MIDDLE_INVALID_ASSEMBLY" in p.stderr, p.stderr
    elif p.returncode:
        raise RuntimeError(p.stderr)
    return p.stdout


def check(folder, source, selected):
    (folder / "root_test.syl").write_text(source)
    result = json.loads(compiler(folder, "inspect", "--json"))
    root, *children = result["hierarchy"]
    assert len(children) == 2 and all(c["module"] == "Reader" for c in children)
    assert len(root["assembly"]) == 4
    for edge in root["assembly"]:
        for location, name in (("offer", "src"), ("request", "dst")):
            span = edge.pop(location)
            assert source[span["byte_start"]:span["byte_end"]] == edge[name]
        if edge["key"] == "read":
            assert edge["src"] == selected and edge["capacity"] == 2
            assert len(edge["rejected"]) == 2
    outputs = ["a", "b"]
    steps = []
    for value in (0, 1, 127, 255):
        drive = dict(selected=value, fallback=255-value, single=7)
        steps.append(dict(clocks=[], drive=drive, expect=dict.fromkeys(outputs, drive[selected])))
    (folder / "inputs.json").write_text(json.dumps(steps))
    compiler(folder, "sim", "--backend", "cpu-ref", "--stimulus", "inputs.json")
    compiler(folder, "emit", "--out", "pair.sv")
    rtl = (folder / "pair.sv").read_bytes()
    (folder / "pair.sv").unlink()
    return root["assembly"], sha256(rtl).hexdigest()


def main():
    rng = random.Random(SEED)
    src = (HERE / "root_test.syl").read_text()
    provider = (HERE / "source_test.syl").read_text()
    with tempfile.TemporaryDirectory() as path:
        folder = Path(path)
        policy = folder / "source_test.syl"
        policy.write_text(provider)
        baseline = check(folder, src, "selected")
        lines = src.splitlines(keepends=True)
        indices = [i for i, line in enumerate(lines) if line.startswith("@")]
        rows = [lines[i] for i in indices]
        for _ in range(20):
            rng.shuffle(rows)
            for i, row in zip(indices, rows):
                lines[i] = row
            assert check(folder, "".join(lines), "selected") == baseline
        policy.write_text(provider.replace("rank: 1", "rank: 7"))
        changed = check(folder, src, "fallback")
        assert changed[0] != baseline[0] and changed[1] != baseline[1]
        policy.write_text(provider)
        assert check(folder, src, "selected") == baseline
        for old, new, reason in (
            ("2, 5", "2, 1", "ambiguous providers"),
            ("left.data", "left.value", "wrong direction"),
            ("left.data", "left.missing", "unknown port"),
            ("@assembly", "@assembly\n@depends(read, output_b)", "dependency cycle"),
            ("shared_pair)", "single)", "static policy constant"),
            ("@offer(output_a, left.value)", "", "no provider"),
        ):
            (folder / "root_test.syl").write_text(src.replace(old, new))
            compiler(folder, "inspect", "--json", failure=reason)
    print(f"seed={SEED} permutations=20 mutations=6 restored=true rtl_sha256={baseline[1]}")


if __name__ == "__main__":
    main()
