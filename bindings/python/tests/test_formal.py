"""Run real SymbiYosys plus Z3 jobs if the caller enables the toolchain suite."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from syltest import Design, SylcError, assume, bits, check, cover, port

ROOT = Path(__file__).resolve().parents[3]
SKID = ROOT / "examples/formal/checked_skid.syl"
FAULT = ROOT / "examples/verification/backpressure_test.syl"
DELAY = ROOT / "examples/std/pipeline.syl"

if os.environ.get("SYL_REQUIRE_FORMAL") == "1":

    class RealFormalTests(unittest.TestCase):
        def setUp(self):
            temp = tempfile.TemporaryDirectory()
            self.addCleanup(temp.cleanup)
            self.cwd = Path(temp.name)
            self.skid = Design(SKID, "CheckedSkid", cwd=self.cwd)
            self.delay = Design(DELAY, "DelayStage", params={"T_WIDTH": 8}, cwd=self.cwd)
            self.options = {"solver": "z3", "depth": 8}
            self.capture = check(
                "capture", port("delayed") == port("payload").past(), enable=~port("stall").past()
            )

        def test_proof(self):
            proof = self.skid.prove(assume_stream="up", out_dir="proof", **self.options)
            proof.expect("proved")
            self.assertEqual(proof.report["mode"], "prove")
            self.assertEqual(len(proof.report["assertions"]), 2)
            self.assertEqual(proof.out_dir, self.cwd / "proof")
            self.assertTrue((proof.out_dir / "result.json").is_file())
            self.assertIsNone(proof.counterexample)
            with self.assertRaises(ValueError):
                proof.replay()
            with self.assertRaises(TypeError):
                bool(proof)

        def test_saved_instance_and_reset_length(self):
            subprocess.run(
                [self.delay.sylc, "instance", DELAY, "--top", "DelayStage", "--param", "T_WIDTH=8",
                 "--out", "saved.json"],
                check=True, cwd=self.cwd,
            )
            design = Design(DELAY, instance="saved.json", cwd=self.cwd)
            proof = design.prove(self.capture, reset_cycles=2, **self.options).expect("proved")
            self.assertEqual(proof.report["parameters"]["T_WIDTH"], 8)
            self.assertEqual(proof.report["environment"]["synchronous_reset"]["cycles"], 2)

        def test_moved_single_source_instance_proof_and_witness(self):
            source = self.cwd / "register_test.syl"
            source.write_bytes(Path(__file__).with_name(source.name).read_bytes())
            subprocess.run(
                [self.delay.sylc, "instance", source.name, "--top", "Sample", "--param", "W=8",
                 "--out", "saved.json"],
                check=True, cwd=self.cwd,
            )
            moved = self.cwd / "moved" / source.name
            moved.parent.mkdir()
            source.rename(moved)
            design = Design(moved, instance="saved.json", cwd=self.cwd)
            q, d = port("q"), port("d")
            proof = design.prove(check("capture", q == d.past()), **self.options).expect("proved")
            self.assertEqual(proof.report["top"], "moved.register_test.Sample")
            failure = design.bmc(check("wrong", q == d), **self.options).expect("failed")
            failure.replay().expect("reproduced")

        def test_bounded(self):
            result = self.skid.bmc(assume_stream=["up"], **self.options)
            result.expect("bounded")
            self.assertEqual(result.report["depth"], 8)
            with self.assertRaises(AssertionError):
                result.expect("proved")

        def test_cover(self):
            result = self.skid.cover(stream="down", assume_stream="up", **self.options)
            result.expect("covered")
            self.assertEqual(result.report["cover_cycle"], 4)
            self.assertTrue((result.out_dir / result.report["solver_witness"]).is_file())
            self.skid.cover(goal="down_valid", **self.options).expect("covered")

        def test_stream_properties_use_physical_names(self):
            held = port("down_valid").past() & ~port("down_ready").past()
            data = port("down_payload")
            rule = check("stable", data == data.past(), enable=held)
            self.skid.prove(rule, assume_stream="up", **self.options).expect("proved")
            with self.assertRaises(SylcError) as failure:
                self.skid.prove(check("bad_path", port("down.payload") == data), **self.options)
            self.assertIn("unknown top port", failure.exception.diagnostics)

        def test_counterexample(self):
            design = Design(FAULT, "BackpressureProbe", params={"INJECT": True}, cwd=self.cwd)
            failed = design.bmc(**self.options).expect("failed")
            self.assertEqual(failed.exit_code, 1)
            self.assertIn("E_FORMAL_ASSERTION", failed.diagnostics)
            self.assertEqual(failed.native_status, "reproduced")
            self.assertEqual(failed.failure["path"], "BackpressureProbe.assert[0]")
            self.assertTrue(failed.counterexample.is_file())
            replayed = failed.replay(vcd="failure.vcd", stimulus_out="drive.json")
            replayed.expect("reproduced")
            self.assertEqual(replayed.failure, failed.failure)
            self.assertTrue((self.cwd / "failure.vcd").is_file())
            self.assertTrue((self.cwd / "drive.json").is_file())

        def test_property_prove_bmc_and_reachability(self):
            result = self.delay.prove(self.capture, **self.options).expect("proved")
            self.assertEqual(result.report["assertions"], ["property.capture"])
            self.assertEqual(result.report["properties"]["properties"][0]["name"], "capture")
            self.delay.bmc(self.capture, **self.options).expect("bounded")
            reach = cover("reach", port("delayed") == bits(17, width=8))
            report = self.delay.cover(self.capture, reach, **self.options).expect("covered")
            self.assertEqual(report.report["goal"]["name"], "reach")
            self.delay.cover(assume("flow", ~port("stall")), goal="valid", **self.options).expect(
                "covered"
            )
            with self.assertRaisesRegex(ValueError, "one cover"):
                self.delay.cover(reach, goal="valid", **self.options)

        def test_property_counterexample_and_replay(self):
            wrong = check("wrong", port("delayed") == port("payload"))
            failed = self.delay.bmc(wrong, **self.options).expect("failed")
            self.assertEqual(failed.failure["cycle"], 2)
            self.assertEqual(failed.failure["path"], "property.wrong")
            replayed = failed.replay().expect("reproduced")
            self.assertEqual(replayed.failure, failed.failure)
            self.assertTrue((failed.out_dir / "properties.json").is_file())
            corrupt = json.loads(failed.counterexample.read_bytes())
            corrupt["properties"]["properties"][0]["name"] = "changed"
            (self.cwd / "changed.json").write_text(json.dumps(corrupt))
            self.delay.replay("changed.json").expect("invalid")

        def test_property_assumptions_and_unreachable_goal(self):
            stay = assume("held", port("stall"))
            result = self.delay.cover(
                stay, cover("never", port("valid")), **self.options
            ).expect("unreached")
            self.assertEqual(result.exit_code, 1)
            self.assertIsNone(result.counterexample)
            with self.assertRaises(SylcError) as raised:
                self.delay.prove(
                    assume("constrain_output", port("valid")), self.capture, **self.options
                )
            self.assertIn("only inputs", raised.exception.diagnostics)

        def test_property_wide_and_boolean_operations(self):
            design = Design(Path(__file__).with_name("register_test.syl"), "Sample", cwd=self.cwd)
            word = bits((1 << 64) + 1)
            held = assume("word", port("d") == word)
            d, q = port("d"), port("q")
            rule = check(
                "match", ((d == word) & (d.past() == word)).implies(~(q != word) | bits(0))
            )
            design.bmc(held, rule, **self.options).expect("bounded")

        def test_missing_tool_is_not_a_counterexample(self):
            executable = Path(self.skid.sylc)
            if not executable.is_absolute():
                import shutil

                executable = Path(shutil.which(str(executable))).absolute()
            design = Design(SKID, "CheckedSkid", cwd=self.cwd, sylc=executable)
            with patch.dict(os.environ, PATH=str(self.cwd)):
                missing = design.prove(**self.options).expect("missing_tool")
            self.assertIsNone(missing.counterexample)
            with self.assertRaises(AssertionError):
                missing.expect("failed")
