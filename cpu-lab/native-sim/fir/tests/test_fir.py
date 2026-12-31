"""Small offline checks of the FIR generator, integer oracle and trace reader."""
from pathlib import Path
import sys
import struct
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import reference as ref
import tree


class Tree(unittest.TestCase):
    def test_origins_and_boundaries(self):
        self.assertEqual(tree.identity()["source_blobs"], tree.BLOBS)
        for depth, edges in ((2, {1: 0, 2: 2}), (5, {1: 0, 2: 16, 4: 24, 8: 28})):
            limit = 1 << depth
            for n, expected in edges.items():
                with self.subTest(depth=depth, n=n), tempfile.TemporaryDirectory() as temp:
                    folder = Path(temp) / "design"
                    layout = tree.generate(folder, depth, n, True)
                    src = "".join(p.read_text() for p in folder.glob("*.syl"))
                    self.assertEqual(src.count("place FixedFir3<D>"), 2 * (limit-1))
                    self.assertEqual(src.count("reg transport"), limit-2-expected)
                    self.assertEqual(src.count("reg phase"), limit-1)
                    self.assertEqual(layout["cut_edges"], expected)
                    self.assertEqual(sum(layout["owners"], []), list(range(1, limit)))
                    for j in range(2, limit):
                        internal = f"reg transport{j}:" in src
                        self.assertEqual(src.count(f"rx{j}: in"), int(not internal))
                        self.assertEqual(src.count(f"tx{j}: out"), int(not internal))
            driver = tree.driver(depth, True)
            self.assertEqual(driver.count("raw.push_back"), 4*(limit-1) + limit)
            self.assertEqual(driver.count("digest +="), limit)
            self.assertNotIn("dut.obs", tree.driver(depth, False))
        with self.assertRaises(ValueError):
            tree.spans(2, 4)

    def test_integer_math_and_reset(self):
        self.assertEqual([ref.quantize(x) for x in (32, 96, -32, -96)], [0, 2, 0, -2])
        self.assertEqual([ref.quantize(64*x) for x in (2048, -2049)], [2047, -2048])
        p = ref.Pair()
        v = ref.VALID
        p.edge(0, v | 256)
        p.edge(0, 0)
        probe, emitted = p.edge(ref.BOOST, v | 128)
        self.assertEqual(probe[2:], (v | 64, v | (-64 & 4095)))
        self.assertEqual(emitted, (0, 0))
        p.edge(0, 0)
        self.assertEqual(p.edge(0, 0)[1], (v | 320, v | 192))
        p.edge(0, v | 15)
        p.edge(ref.RESET, v | 17)
        self.assertEqual(p.edge(0, 0)[0], (0, 0, 0, 0))

    def test_stream_alignment(self):
        for depth in (2, 5):
            rows = list(ref.frames(depth, ref.stimulus(128)))
            period = 1 << depth
            expected = list(range(4 + period-1 + 3*depth-1, len(rows)-32+3*depth-1, period))
            for j in range(period):
                self.assertEqual([t for t, (_, leaves) in enumerate(rows)
                                  if leaves[j] & ref.VALID], expected)
            self.assertEqual(rows[-1][1], [0]*period)

    def test_barrier_accounting(self):
        with tempfile.TemporaryDirectory() as temp:
            work = Path(temp)
            (work / "barrier0.bin").write_bytes(struct.pack("<QQ", 10, 20))
            (work / "barrier1.bin").write_bytes(struct.pack("<QQ", 13, 22))
            rows = [dict(worker=0, barrier_samples=1, idle_ns=3, release_ns=7),
                    dict(worker=1, barrier_samples=1, idle_ns=0, release_ns=9)]
            ref.check_barriers(work, rows, 1)
            rows[0]["idle_ns"] = 4
            with self.assertRaisesRegex(ValueError, "accounting"):
                ref.check_barriers(work, rows, 1)
            (work / "barrier0.bin").write_bytes(struct.pack("<QQ", 10, 12))
            with self.assertRaisesRegex(ValueError, "ordering"):
                ref.check_barriers(work, rows, 1)

    def test_reader_faults(self):
        words = ref.stimulus(16)
        with tempfile.TemporaryDirectory() as temp:
            paths = [Path(temp) / str(i) for i in range(2)]
            chunks = [bytearray(), bytearray()]
            for probes, leaves in ref.frames(2, words):
                chunks[0] += ref.packed(probes[0])
                chunks[1] += ref.packed((*probes[1], *leaves[:2], *probes[2], *leaves[2:]))
            for p, data in zip(paths, chunks):
                p.write_bytes(data)
            self.assertEqual(ref.check(paths, 2, words, True), [4]*4)
            for position, error in [(0, "cycle 0 node 2 input"), (8, "cycle 0 node 2 leaf-low"),
                                    (-1, "node 3 leaf-high")]:
                bad = chunks[1].copy()
                bad[position] ^= 1
                paths[1].write_bytes(bad)
                with self.assertRaisesRegex(ValueError, error):
                    ref.check(paths, 2, words, True)
            paths[1].write_bytes(chunks[1] + b"x")
            with self.assertRaisesRegex(ValueError, "extra"):
                ref.check(paths, 2, words, True)


if __name__ == "__main__":
    unittest.main()
