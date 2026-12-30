"""Boundary tests for route report validation. No FPGA tools required."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools" / "long"))
import route
import series


class RouteTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name)

    def test_wrong_clock_and_slack(self):
        report = dict(utilization={k: dict(used=1) for k in
                                   ["TRELLIS_COMB", "TRELLIS_FF", "MULT18X18D", "DP16KD"]},
                      fmax=dict(clk=dict(achieved=20, constraint=25)))
        path = self.path/"report.json"
        path.write_text(json.dumps(report))
        self.assertEqual(route.ecp5(self.path)["setup_slack_ns"], -10)
        report["fmax"]["clk"]["constraint"] = 24
        path.write_text(json.dumps(report))
        with self.assertRaisesRegex(ValueError, "constraint"):
            route.ecp5(self.path)

    def test_incomplete_route(self):
        (self.path/"vivado.log").write_text("")
        (self.path/"util.rpt").write_text(
            "| Slice LUTs | 7 |\n| Register as Flip Flop | 9 |\n| Block RAM Tile | 0.5 |\n| DSPs | 1 |")
        (self.path/"critical.txt").write_text("max -1.2 a b\nmin 0.05 c d\n")
        report = self.path/"route.rpt"
        report.write_text("# of nets with routing errors... : 1 :")
        with self.assertRaisesRegex(ValueError, "incomplete"):
            route.vivado(self.path)
        report.write_text("# of nets with routing errors... : 0 :\n# of routable nets... : 9 :\n"
                          "# of fully routed nets... : 9 :")
        result = route.vivado(self.path)
        self.assertEqual(result["bram"], .5)
        self.assertEqual(result["setup_slack_ns"], -1.2)
        (self.path/"vivado.log").write_text("CRITICAL WARNING: bad constraint")
        with self.assertRaisesRegex(ValueError, "warning"):
            route.vivado(self.path)

    def test_timing_miss_is_still_reported(self):
        self.assertFalse(route.critical("CRITICAL WARNING: [Timing 38-282] Unmet timing"))
        self.assertTrue(route.critical("CRITICAL WARNING: [Designutils 20-1307] Invalid XDC"))

    def test_stale_rtl(self):
        (self.path/"rtl").mkdir()
        (self.path/"configuration.json").write_text(json.dumps(dict(top="Foo", sources={}, rtl={"Foo.sv":"stale"})))
        (self.path/"rtl"/"filelist.f").write_text("Foo.sv\n")
        (self.path/"rtl"/"Foo.sv").write_text("module Foo; endmodule")
        with self.assertRaisesRegex(ValueError, "stale"):
            route.stage(self.path, self.path, False)

    def test_timing_failure_retains_evidence_without_success_percentiles(self):
        row = dict(profile="dual", backend="ecp5", device="chip", version="a", yosys="b",
                   seed=2026, clock_sha256="clock", timing_ok=False, hold_checked=False)
        report = series.summarize([row])
        self.assertEqual(report["rows"], [row])
        self.assertEqual(report["failures"], {"dual": 1})
        self.assertEqual(report["metrics"], {"dual": {}})
        self.assertFalse(report["all_timing_ok"])

    def test_mixed_samples(self):
        row = dict(profile="dual", rtl={}, params={}, image="image", cycles=42, backend="ecp5",
                   device="chip", version="a", yosys="b", seed=17, clock_sha256="clock")
        for change in [{"cycles": 43}, {"device": "other"}, {"version":"old"}, {"rtl":{"x":1}}]:
            with self.assertRaises(ValueError):
                series.summarize([row, row | change])


if __name__ == "__main__":
    unittest.main()
