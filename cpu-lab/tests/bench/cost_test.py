from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
from cost import comparable_trace, read_filelist
from cost_manifest import HOSTS, make


class CostTest(unittest.TestCase):
    def test_filelist_uses_compiler_order_and_rejects_escape(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            (path / "build").mkdir()
            folder = path / "build"
            (folder / "z.sv").write_bytes(b"module dependency; endmodule")
            (folder / "a.sv").write_bytes(b"module top; endmodule")
            listing = folder / "filelist.f"
            listing.write_text("z.sv\na.sv\n")
            self.assertEqual(
                read_filelist(folder), b"module dependency; endmodule\nmodule top; endmodule"
            )
            listing.write_text("../external.sv\n")
            with self.assertRaisesRegex(ValueError, "outside build directory"):
                read_filelist(folder)

    def test_only_inactive_payloads_and_pre_reset_state_are_normalized(self):
        rows = [
            {"cycle": 0, "drive": {"rst": 1}, "pre": {"other": "x"},
             "post": {"mul_done": 0, "mul_tag": 7, "req_valid": "x", "req_data": 13}},
            {"cycle": 1, "drive": {"rst": 0}, "pre": {"mul_done": 1, "mul_tag": 8},
             "post": {"req_valid": 0, "req_data": 42, "count": 12}},
        ]
        observed = comparable_trace(rows)
        self.assertEqual(observed[0]["pre"], {})
        self.assertEqual(observed[0]["post"], {"mul_done": 0, "req_valid": "x", "req_data": 13})
        self.assertEqual(observed[1]["pre"], {"mul_done": 1, "mul_tag": 8})
        self.assertEqual(observed[1]["post"], {"req_valid": 0, "count": 12})
        self.assertEqual(rows[0]["post"]["mul_tag"], 7)

    def test_staged_registered_matrix(self):
        result = make(dict.fromkeys("ABC", "a" * 40), HOSTS)
        self.assertEqual(len(result["workloads"]), 6)
        for workload in result["workloads"].values():
            self.assertEqual(workload["kind"], "heavy")
            self.assertEqual(set(workload["variants"]), {"A", "B", "C"})
            self.assertEqual(workload["reference"], "A")
            self.assertEqual(workload["equal_outputs"], ["trial/comparison.json"])


if __name__ == "__main__":
    unittest.main()
