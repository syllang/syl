"""Probe data integrity without requesting a measurement window."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bench"))
import feedback
import interactive
import mvp


class TrialTests(unittest.TestCase):
    def test_failed_trial_is_excluded_and_blocks_its_scenario(self):
        row = {"ok": True, "record": {"samples_ns": [500_000_000]}, "peak_rss_kib": 100}
        self.assertTrue(interactive.summary([row], "body", 1)["ok"])
        result = interactive.summary([row, {"ok": False}], "body", 2)
        self.assertFalse(result["ok"])
        self.assertEqual(result["failed"], 1)
        self.assertEqual(result["p95_ns"], 500_000_000)
        row["record"]["samples_ns"][0] += 1
        self.assertFalse(interactive.summary([row], "signature", 1)["ok"])

    def test_reject_stale_design_and_debug_records(self):
        payload = {"profile": "release", "scenario": "signature", "record": {
            "queries": {"parsed_file": 1, "unit_elaboration": 1, "workspace_elaboration": 0},
            "memory": {"rss_kib": 10, "hwm_kib": 20},
        }}

        def parse():
            return interactive.parse_session("SYL_PERF_PRODUCT " + json.dumps(payload), "signature")

        self.assertEqual(parse(), payload["record"])
        payload["profile"] = "debug"
        with self.assertRaisesRegex(ValueError, "profile"):
            parse()
        payload["profile"] = "release"
        payload["record"]["queries"]["unit_elaboration"] = 0
        with self.assertRaisesRegex(ValueError, "new design"):
            parse()

    def test_mvp_budget_inclusive_and_measured_to_nanoseconds(self):
        times = [31_000_000] * 6 + [42_000_000]
        data = {"SESSION": {"four_snapshot_rss_kb": 40_000, "four_snapshot_hwm_kb": 40_000,
                            "cold_mvp_hwir_us": {"samples_ns": times.copy()}},
                "EMIT": {"cold_mvp_emit_us": {"samples_ns": times}}}
        self.assertFalse(mvp.assess(data)["misses"])
        times[-1] += 1
        data["SESSION"]["four_snapshot_hwm_kb"] += 1
        self.assertEqual(mvp.assess(data)["misses"], ["hwm_kib", "emit_p95_ns"])

    def test_mvp_hwir_gates_independent_of_emit_and_memory(self):
        times = [42_000_000, 1, 31_000_000, 2, 32_000_000, 3, 33_000_000]
        data = {"SESSION": {"four_snapshot_rss_kb": 12, "four_snapshot_hwm_kb": 14,
                            "cold_mvp_hwir_us": {"samples_ns": times}},
                "EMIT": {"cold_mvp_emit_us": {"samples_ns": [25_000_000] * 7}}}
        self.assertFalse(mvp.assess(data)["misses"])
        times[2] += 1
        self.assertEqual(mvp.assess(data)["misses"], ["hwir_p50_ns"])
        times[2] -= 1
        times[0] += 1
        self.assertEqual(mvp.assess(data)["misses"], ["hwir_p95_ns"])
        times.pop()
        with self.assertRaisesRegex(ValueError, "hwir"):
            mvp.assess(data)

    def test_unmatched_configuration_rejects_existing_rtl(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            report = {"top": "V11", "mode": "concrete", "modules": ["V11"],
                      "parameters": {"DUAL": True}, "filelist": ["V11.sv"],
                      "interface": {"canonical_path": ["V11"], "ports": [{"name": "clk", "effective_width": 1}]}}
            selected = {"top": "V11", "parameters": {"DUAL": True}, "port_widths": {"clk": 1}}
            (folder / "filelist.f").write_text("V11.sv\n")
            (folder / "V11.sv").write_text("module V11; endmodule\n")
            (folder / "report.json").write_text(json.dumps(report))
            self.assertIn("V11.sv", interactive.check_rtl(folder, "V11", selected))
            with self.assertRaisesRegex(ValueError, "concrete ports"):
                interactive.check_rtl(folder, "V11", dict(selected, port_widths={"clk": 2}))
            with self.assertRaisesRegex(ValueError, "selected instance"):
                interactive.check_rtl(folder, "V11", {"parameters": {"DUAL": False}})

    def test_v11_resolves_the_direct_execution_binding(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            case = interactive.case_for(folder, "V11")
            files = {
                case["target"]: "    place V11Units<LATENCY>(x)\n",
                "bindings/v11.syl": "// comment\n@assembly()\n@offer(x, y)\ncell V11Units<LATENCY: nat>(x) {\n    place V0Units<LATENCY>(x)\n}",
                "bindings/v0.syl": "cell V0Units<LATENCY: nat>(x) {}",
            }
            for name, source in files.items():
                path = Path(case["root"]) / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(source)
            spec = interactive.stage_navigation(case, files, folder / "closure")
            self.assertEqual(spec["definition"], {"path": "bindings/v11.syl", "line": 1})
            self.assertEqual(spec["position"], {"line": 0, "character": 11})

            closure = folder / "closure"
            target = closure / "bindings/v11.syl"
            doc = {"version": 1, "uri": (closure / case["target"]).as_uri()}
            opened = {**doc, "text": files[case["target"]]}
            diagnostics = {**doc, "diagnostics": []}
            request = {"textDocument": doc, "position": spec["position"]}
            start = {"line": 1, "character": 0}
            end = {"line": 3, "character": 24}
            answer = {"uri": target.as_uri(), "range": {"start": start, "end": end}}
            events = [
                {"direction": "client", "message": {"method": "textDocument/didOpen",
                                                     "params": {"textDocument": opened}}},
                {"direction": "server", "message": {"method": "textDocument/publishDiagnostics",
                                                     "params": diagnostics}},
                {"direction": "client", "message": {"id": 2, "method": "textDocument/definition",
                                                     "params": request}},
                {"direction": "server", "message": {"id": 2, "result": answer}},
            ]
            interactive.validate_navigation(closure, spec, events, 1)
            for obj, key, bad in [(start, "line", 3), (end, "line", 2), (answer, "uri", doc["uri"]),
                                  (doc, "version", 0), (diagnostics, "version", 0), (opened, "version", 0),
                                  (events[-1]["message"], "id", 1)]:
                original = obj[key]
                obj[key] = bad
                with self.assertRaises(ValueError):
                    interactive.validate_navigation(closure, spec, events, 1)
                obj[key] = original
            target.write_text(files["bindings/v11.syl"].replace("V11Units", "WrongCell"))
            with self.assertRaisesRegex(ValueError, "declaration"):
                interactive.validate_navigation(closure, spec, events, 1)

    def test_feedback_requires_an_unambiguous_location(self):
        source = "out_tag: out UInt<T>, result: out UInt<32>,\nreg quotient: Bit\nresult := quotient"
        spec, changed, _, lines = feedback.spec_for("fx.syl", source, "signature")
        self.assertEqual(lines, {0})
        self.assertEqual(spec["definition"]["line"], 1)
        self.assertIn("MissingResult", changed)
        with self.assertRaises(ValueError):
            feedback.spec_for("fx.syl", source + "\nresult := quotient", "body")


if __name__ == "__main__":
    unittest.main()
