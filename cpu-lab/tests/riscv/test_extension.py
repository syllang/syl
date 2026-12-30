"""Move a custom-1 R operation between lanes without touching host source."""
from pathlib import Path
import subprocess
import sys
import tempfile

import test_v1 as v1
from test_faults import words


def main(out):
    lab = v1.LAB
    installer = v1.HERE.parents[1]/"cores/riscv/install.py"
    template = (v1.HERE/"bindings/test_extension.syl").read_text()
    # Counted loop. Both the second slot of a warm pair and the head
    # contain the extension. The second operation reads the first result.
    stream = [0xffe00093, 0x00300113, 0x00400513, 0x13,
              0x00120213, 0x002081ab, 0x004182ab, 0x00130313,
              0xfff50513, 0xfe0516e3, 0x100073]
    custom = [5, 6]
    equivalent = stream.copy()
    for index in custom:
        equivalent[index] = (stream[index] & ~0x7f) | 0x4033
    for lane in [0, 1, None]:
        if lane is None:
            v1.LAB = lab
        else:
            bindings = out/f"custom{lane}"
            bindings.mkdir()
            src = template.replace("LANE == 1", f"LANE == {lane}")
            (bindings/"extension.syl").write_text(src)
            v1.LAB = out/f"pkg{lane}"
            subprocess.run([sys.executable, "-B", installer, "--lab", lab,
                            "--bindings", bindings, "--out", v1.LAB], check=True)
        for x in [32, 64]:
            if lane == 1:
                single = out/f"single{x}"
                single.mkdir()
                cfg = v1.params(x, True, True, True, True, False, False)
                v1.compile_rtl(single, cfg, 20261230)
                rejected, _ = v1.simulate(single, words(*stream))
                assert rejected[-1] == ("T", v1.BASE+20, 2, stream[5])
            for queued in ([False, True] if lane is not None else [False]):
                d = out/f"sim{lane}-{x}-{queued}"
                d.mkdir()
                cfg = dict(v1.params(x, True, True, True, True, True, False),
                           QUEUE=queued, RF=int(queued))
                v1.compile_rtl(d, cfg, 20261230)
                observed, stats = v1.simulate(d, words(*stream))
                if lane is None:
                    assert observed[-1] == ("T", v1.BASE+20, 2, stream[5])
                    continue
                oracle = v1.reference(words(*equivalent), x)
                expected = [(op, pc, stream[(pc-v1.BASE)//4] if op == "R" else instruction, state)
                            for op, pc, instruction, state in oracle]
                assert observed == expected, (x, lane, observed, expected)
                pairs = [int(l.split()[2], 16)-v1.BASE for l in (d/"rtl.txt").read_text().splitlines()
                         if l.startswith("P ")]
                assert (20 in pairs) == (lane == 1), (x, lane, pairs)
                assert (28 in pairs) == (lane == 0), (x, lane, pairs)
                print(f"PASS lane={lane} X={x} QUEUE={queued} pairs={stats['pairs']}")
    print("PASS single-lane rejection and removal traps on both widths")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        main(Path(tmp))
