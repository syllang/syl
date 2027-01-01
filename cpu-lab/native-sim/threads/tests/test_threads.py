"""Static fixture invariants, malformed traces and optional real cross-engine replay."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
from ring import compare, source, spans


def expected(tiles, depth, cycles):
    state = [0] * tiles
    mask = (1 << 64) - 1
    raw = bytearray()
    for t in range(cycles):
        fan = t
        for k in range(depth):
            fan = (fan * (5 + 2*k) ^ t) & mask
        pending = []
        for i in range(tiles):
            x = (state[i-1] + i + 1) ^ state[i]
            for k in range(depth):
                x = (x * (3 + 2*k) ^ fan) & mask
            raw += x.to_bytes(8, "little")
            pending.append(x)
        if t >= 4:
            state = pending
    return raw


class Threads(unittest.TestCase):
    def test_register_ownership_and_cuts(self):
        for n in [1, 2, 4, 8]:
            layout = spans(11, n)
            self.assertEqual([i for span in layout for i in span], list(range(11)))
            for span in layout:
                src = source(11, 7, span)
                self.assertEqual(src.count("signal fan"), 7)
                self.assertEqual(src.count("reg q"), len(span))
                self.assertEqual(src.count("next q"), len(span))
                self.assertIn("(rx +" if n > 1 else "(q10 +", src)

    def test_first_last_and_partial(self):
        with tempfile.TemporaryDirectory() as d:
            ref, left, right = (Path(d) / p for p in ("ref", "left", "right"))
            ref.write_bytes(bytes(range(48)))
            left.write_bytes(bytes(range(8)) + bytes(range(24, 32)))
            data = bytes(range(8, 24)) + bytes(range(32, 48))
            right.write_bytes(data)
            compare(ref, [left, right], 2, 3)
            for corrupt, message in [(b"x" + data[1:], "cycle 0 tile 1"),
                                     (data[:-1], "cycle 1 tile 2"),
                                     (data + b"x", "extra")]:
                right.write_bytes(corrupt)
                with self.assertRaisesRegex(ValueError, message):
                    compare(ref, [left, right], 2, 3)

    @unittest.skipUnless(os.environ.get("T10_EXAMPLE"), "requires locked release example")
    def test_partition_details(self):
        tool = Path(os.environ["T10_EXAMPLE"]).resolve(strict=True)
        with tempfile.TemporaryDirectory(dir=os.environ.get("T10_TMP")) as d:
            out = Path(d)
            ref = out / "reference.bin"
            ref.write_bytes(expected(11, 7, 31))
            for n in (1, 2, 4, 8):
                work = out / str(n)
                work.mkdir()
                sources = []
                for i, span in enumerate(spans(11, n)):
                    path = work / f"part{i}.syl"
                    path.write_text(source(11, 7, span))
                    sources.append(path)
                result = subprocess.check_output([tool, "detail", "31", "11", *sources],
                                                 cwd=work, timeout=30)
                workers = json.loads(result)["workers"]
                self.assertEqual([w["commits"] for w in workers], [31] * n)
                parts = [work / f"part{i}.bin" for i in range(n)]
                compare(ref, parts, 31, 11)
                # Change the first tile in the final partition after reset.
                width = len(spans(11, n)[-1])
                data = bytearray(parts[-1].read_bytes())
                data[5 * width * 8] ^= 1
                parts[-1].write_bytes(data)
                with self.assertRaisesRegex(ValueError, f"cycle 5 tile {11-width} "):
                    compare(ref, parts, 31, 11)

    @unittest.skipUnless(os.environ.get("T10_CPUS"), "requires allocated cores")
    def test_real_ring(self):
        with tempfile.TemporaryDirectory(dir=os.environ["T10_TMP"]) as d:
            out = Path(d) / "pilot"
            subprocess.run([sys.executable, HERE / "run.py", out, "--pilot", "--tiles", "11",
                            "--cycles", "31", "--depth", "7", "--cpus", os.environ["T10_CPUS"]],
                           check=True)
            for n in (1, 2, 4, 8):
                path = out / str(n)
                self.assertEqual((path / "rtl.bin").read_bytes(), expected(11, 7, 31))
                report = json.loads((path / "report.json").read_text())
                self.assertIsNone(report["analysis"])
                workers = report["profile"]["workers"]
                self.assertEqual(len(workers), n)
                for w in workers:
                    self.assertEqual(w["commits"], 31)
                    self.assertEqual(w["barrier_calls"], 31 if n > 1 else 0)
                    self.assertEqual(w["idle_ns"] + w["release_ns"], w["barrier_call_ns"])


if __name__ == "__main__":
    unittest.main()
