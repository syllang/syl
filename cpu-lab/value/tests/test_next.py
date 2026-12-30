"""Compare the whole-register driver contract against a pinned Syl compiler."""

import argparse
import subprocess
import tempfile
from pathlib import Path

CELL = "cell T<A:bool>(clk:in Clock,i:in Bit)->o:Bit{reg q:Bit %s o:=q}"
CASES = {
    "hold": CELL % "if A { next q:=i }",
    "shadow": CELL % "if A { next q:=i reg q:Bit next q:=not i }",
    "export": CELL % "if A { reg t:Bit next t:=i next q:=t } else { next q:=i }",
    "reset": "cell T(clk:in Clock,rst:in Reset,i:in Bit)->o:Bit{reg q:Bit reset(rst,0) next q:=i o:=q}",
    "disjoint": "cell T(i:in Bit)->y:UInt<2>{y[0]:=i y[1]:=i}",
    "overlap": "cell T(i:in Bit)->y:UInt<2>{y[0]:=i y[0]:=i y[1]:=i}",
    "loop": CELL % "for j in 0..2 {next q:=i}",
    "duplicate": CELL % "if A { next q:=i } next q:=i",
    "domain": "cell T<A:Domain,B:Domain>(ca:in Clock<A>,rb:in Reset<B>)->o:Bit {reg q:Bit reset(rb,0) next q:=1 o:=q}",
    "partial": CELL % "next q[0]:=i",
}


def build(compiler, root, case):
    source = root / "test.syl"
    source.write_text(case)
    result = subprocess.run(
        [compiler, "build", "--top", "T", "--out-dir", "rtl", "--source-map", "source.json",
         "--diagnostics-format", "json", source.name],
        capture_output=True, cwd=root, check=False,
    )
    files = {p.relative_to(root): p.read_bytes() for p in root.rglob("*")
             if p.is_file() and (p.suffix == ".sv" or p.name == "source.json")}
    for path in files:
        (root / path).unlink()
    return result.returncode, result.stderr, files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    for name, case in CASES.items():
        with tempfile.TemporaryDirectory() as tmp:
            expected = build(args.baseline.resolve(), Path(tmp), case)
            actual = build(args.candidate.resolve(), Path(tmp), case)
            print(name, actual[0], actual[1].decode(), list(actual[2]))
            assert expected == actual, name
            if name in {"hold", "shadow", "export", "reset", "disjoint"}:
                assert not actual[0] and len(actual[2]) >= 2, name
            else:
                assert actual[0] and actual[1], name


if __name__ == "__main__":
    main()
