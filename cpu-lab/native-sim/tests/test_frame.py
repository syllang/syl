"""Exercise the on-disk protocol without invoking either simulator."""
import hashlib
import json
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from build_verilator import optimization_flags
from compare import COMMON, compare
from verify_inputs import check


def row(*words):
    return struct.pack('<' + 'Q' * len(words), *words)


class FrameTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.left, self.right = (Path(root.name) / side for side in ('a', 'b'))
        self.bus = row(65537, 1, 0x80000000, 4, 0, 0, 37, 0)
        self.retire = row(65537, 2, 0x80000000, 3, 37, 0, 0)
        for path in self.left, self.right:
            path.mkdir()
            summary = dict.fromkeys(COMMON, 0)
            summary.update(cycles=65538, mode='detail', raw_start=65536, raw_end=65538)
            (path / 'summary.json').write_text(json.dumps(summary))
            for name in ('events.bin', 'uart.bin', 'traps.bin'):
                (path / name).touch()
            self.trace(path, self.bus + self.retire)

    def trace(self, path, data):
        (path / 'raw.bin').write_bytes(data)
        (path / 'chunks.txt').write_text(
            f'0 65536 {hashlib.sha256(b"").hexdigest()}\n'
            f'65536 65538 {hashlib.sha256(data).hexdigest()}\n')

    def test_first_difference(self):
        self.assertFalse(compare(self.left, self.right))
        for data, field in [(self.bus + self.bus + self.retire, 'tag'),
                            (self.retire + self.bus, 'tag'),
                            (self.bus, 'missing'),
                            (self.bus[:-16] + row(38, 0) + self.retire, 'rdata')]:
            with self.subTest(field=field):
                self.trace(self.right, data)
                result = compare(self.left, self.right)
                self.assertEqual(result['replay'], [65536, 65538])
                self.assertEqual(result['raw.bin']['cycle'], 65537)
                self.assertEqual(result['raw.bin']['field'], field)

    def test_bad_tail(self):
        self.trace(self.right, self.bus[:-1])
        with self.assertRaises(struct.error):
            compare(self.left, self.right)
        (self.right / 'chunks.txt').write_text('')
        with self.assertRaises(ValueError):
            compare(self.left, self.right)

    def test_make_flag_order(self):
        result = optimization_flags(
            "g++ -Os -O3 -march=native -c VSystemCore.cpp\n"
            "g++ -O3 -march=native -Os -c -o verilator.o /tmp/verilator.cpp\n")
        self.assertEqual(result['VSystemCore.cpp']['effective'], '-O3')
        self.assertEqual(result['verilator.cpp']['effective'], '-Os')

    def test_lock(self):
        manifest = self.right / 'lock'
        manifest.write_text(hashlib.sha256(b'').hexdigest() + '  uart.bin\n')
        check(self.left, manifest)
        (self.left / 'uart.bin').write_bytes(b'x')
        with self.assertRaises(ValueError):
            check(self.left, manifest)


if __name__ == '__main__':
    unittest.main()
