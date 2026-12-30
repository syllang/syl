import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
from cost_manifest import make
from meter import digest, write_json
from physical import CLOCK_SDC, route_arguments, synthesis_script
from physical_reuse import RESOURCE_METRICS, SEALED, reused_measurements
from xc7 import mapping_script


class PhysicalReuseTest(unittest.TestCase):
    def test_reuse_requires_exact_input_route_and_rtl(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            sample = root / "previous"
            prior = sample / "inputs/trial"
            current = root / "current"
            current.mkdir()
            previous_scripts = sample / "inputs/bench"
            previous_scripts.mkdir(parents=True)
            files = {}
            for name in ("cost.py", "xc7.py", "physical.py"):
                source = previous_scripts / name
                source.write_text("fixed earlier source")
                files["bench/" + name] = digest(source)
            write_json(root / "inputs.json", files)
            for folder in ("rtl", "xc7", "ecp5"):
                (prior / folder).mkdir(parents=True)
            tool = Path(sys.executable).resolve()
            rows = [{"cycle": 0, "drive": {"rst": 1}}]
            config = {"LATENCY": 1}
            rtl = b"module Top; endmodule\n"
            for path in (prior, current):
                (path / "design.sv").write_bytes(rtl)
                write_json(path / "endpoint.json", {"source": {"top.syl": "frozen-input"}})
            write_json(prior / "workload.json", {"config": config, "seed": 2026})
            (prior / "rtl/sv.jsonl").write_text(json.dumps(rows[0]) + "\n")
            (prior / "xc7/map.ys").write_text(mapping_script("Top"))
            (prior / "ecp5/map.ys").write_text(synthesis_script("Top"))
            clock = prior / "ecp5/clock.sdc"
            clock.write_text(CLOCK_SDC)
            write_json(prior / "xc7/mapped.json", {})
            write_json(prior / "ecp5/report.json", {})
            write_json(prior / "xc7/tool.json", {
                "top": "Top", "rtl_sha256": digest(prior / "design.sv"),
                "yosys_sha256": digest(tool), "script_sha256": digest(prior / "xc7/map.ys"),
            })
            write_json(prior / "ecp5/tools.json", {
                "top": "Top", "seed": 2026, "rtl_sha256": digest(prior / "design.sv"),
                "sdc_sha256": digest(clock),
                "synthesis": {"sha256": digest(tool), "argv": [str(tool), "-Q", "-s", "map.ys"]},
                "place_route": {"sha256": digest(tool), "argv": route_arguments(str(tool))},
            })
            write_json(prior / "metrics.json", dict(
                dict.fromkeys(RESOURCE_METRICS, 1), synth_ms=2, route_ms=500,
            ))
            write_json(sample / "trial.json", {
                "ok": True, "outputs": {"trial/" + name: digest(prior / name) for name in SEALED},
            })

            def compare(observed=rows):
                return reused_measurements(sample, current, "Top", config, 2026, observed, tool, tool)

            metrics, evidence = compare()
            self.assertEqual(evidence["mode"], "cited", evidence)
            self.assertNotIn("synth_ms", metrics)
            self.assertNotIn("route_ms", metrics)
            self.assertEqual(set(metrics), set(RESOURCE_METRICS))
            self.assertIsNone(compare([{"cycle": 0, "drive": {"rst": 0}}])[0])
            clock.write_text(CLOCK_SDC.replace("40", "41"))
            self.assertIsNone(compare()[0])
            clock.write_text(CLOCK_SDC)
            (current / "design.sv").write_bytes(rtl + b"\n")
            self.assertIsNone(compare()[0])
            (current / "design.sv").write_bytes(rtl)
            write_json(current / "endpoint.json", {"source": {"top.syl": "changed-input"}})
            self.assertIsNone(compare()[0])

    def test_retest_disables_mixed_process_totals(self):
        manifest = make(dict.fromkeys("ABC", "a" * 40), ["V0"], Path("/frozen"))
        for case in manifest["workloads"].values():
            self.assertFalse(case["compare_process_totals"])
            self.assertIn("compile_peak_rss_kib", case["required_metrics"])
            self.assertNotIn("route_ms", case["required_metrics"])
            self.assertIn("trial/physical-evidence.json", case["outputs"])
            self.assertIn("{sample}", case["variants"]["C"]["argv"][-1])


if __name__ == "__main__":
    unittest.main()
