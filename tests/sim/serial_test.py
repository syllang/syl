import os
from pathlib import Path
import sys
import termios
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples/boards/icebreaker"))
from check_serial import check_records, serial_blocks, serial_port


def record(n):
    return b"SY" + bytes([n, n ^ 255])


class SerialTest(unittest.TestCase):
    def test_every_attachment_and_chunk_boundary(self):
        for initial in range(256):
            stream = b"".join(record((initial + i) & 255) for i in range(4))
            for offset in range(4):
                blocks = (bytes([byte]) for byte in stream[offset:])
                first = check_records(blocks, 3, live=True)
                self.assertEqual(first, (initial + int(offset != 0)) & 255)

    def test_capture_rejects_corruption_loss_duplication_and_truncation(self):
        valid = record(255) + record(0)
        self.assertEqual(check_records([valid], 2, 255), 255)
        for index in range(len(valid)):
            bad = bytearray(valid)
            bad[index] ^= 1
            with self.subTest(index=index), self.assertRaises(ValueError):
                check_records([bad], 2, 255)
        for bad in (
            record(255) + record(1),
            record(255) + record(255),
            valid[:-1],
            valid + b"!",
            valid[1:],
            b"",
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check_records([bad], 2)
        with self.assertRaisesRegex(ValueError, "sequence"):
            check_records([valid], 2, 0)

    def test_live_never_silently_resynchronizes(self):
        with self.assertRaisesRegex(ValueError, "no SY"):
            check_records([b"noise" + record(0)], 1, live=True)
        with self.assertRaisesRegex(ValueError, "header"):
            check_records([record(11) + b"x" + record(12)], 2, live=True)

    def test_posix_serial_path_and_timeout_restore_line_settings(self):
        master, slave = os.openpty()
        try:
            saved = termios.tcgetattr(slave)
            with serial_port(os.ttyname(slave)) as fd:
                active = termios.tcgetattr(slave)
                self.assertEqual(active[4:6], [termios.B115200] * 2)
                self.assertEqual(active[2] & termios.CSIZE, termios.CS8)
                self.assertFalse(active[2] & (termios.PARENB | termios.CSTOPB))
                # Include LF, CR, XON, XOFF, control and high-bit bytes.
                payload = b"".join(record(n) for n in range(256))
                self.assertEqual(os.write(master, payload), len(payload))
                first = check_records(serial_blocks(fd, 2.0), 256, live=True)
                self.assertEqual(first, 0)
                with self.assertRaises(TimeoutError):
                    next(serial_blocks(fd, 0.01))
            self.assertEqual(termios.tcgetattr(slave), saved)
        finally:
            os.close(master)
            os.close(slave)


if __name__ == "__main__":
    unittest.main()
