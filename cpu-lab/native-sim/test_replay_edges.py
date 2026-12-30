"""Block boundary and record order counterexamples without running either board."""
import json
from pathlib import Path
import struct
import tempfile
import unittest

from test_accept import CHUNK, chunks, sha
from test_replay import first_diff, replay


class ReplayEdges(unittest.TestCase):
    def test_empty_tail_cannot_mask_a_missing_chunk(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            paths = [root / 'a', root / 'b']
            for i, path in enumerate(paths):
                path.mkdir()
                (path / 'summary.json').write_text(json.dumps(dict(cycles=CHUNK + i)))
                text = f'0 {CHUNK} {sha(b"")}\n'
                if i:
                    text += f'{CHUNK} {CHUNK+1} {sha(b"")}\n'
                (path / 'chunks.txt').write_text(text)
            self.assertEqual(replay([], None, paths, root), dict(cycle=CHUNK, field='EOF'))
            with self.assertRaises(ValueError):
                chunks(paths[0], CHUNK + 1)

    def test_writes_cannot_be_reordered_or_coalesced(self):
        def store(cycle, byte):
            return struct.pack('<8Q', cycle, 1, 0x10000000, 1, 1, byte, 0, 0)

        a, b, c = store(5, 1), store(6, 2), store(7, 2)
        diff = first_diff(a + b + c, store(5, 2) + store(6, 1) + c)
        self.assertEqual((diff['cycle'], diff['field']), (5, 'wdata'))
        self.assertEqual(first_diff(a + b + c, a + b)['cycle'], 7)
        retire = struct.pack('<7Q', 5, 2, 0x80000004, 3, 0, 0, 0)
        self.assertEqual(first_diff(a + retire, retire + a)['cycle'], 5)


if __name__ == '__main__':
    unittest.main()
