"""The Python API guards boundaries even before invoking a simulator or solver."""

from __future__ import annotations

import json
import operator
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from syltest import Design, ProtocolError, UnknownValue, Value, assume, bits, check, cover, port
from syltest._properties import properties_json


class ValueTests(unittest.TestCase):
    def test_numeric_and_four_state_conversion(self):
        self.assertEqual(int(Value("001010")), 10)
        self.assertEqual(Value("001010").signed, 10)
        self.assertEqual(Value("1010").signed, -6)
        self.assertTrue(Value("1"))
        self.assertFalse(Value("000"))
        self.assertEqual(Value("0zx1"), "0zx1")
        self.assertNotEqual(Value("1"), Value("01"))
        self.assertEqual(hex(Value("1" + "0" * 128)), hex(1 << 128))
        for value in ("x", "z", "101z", "10x0"):
            unknown = Value(value)
            self.assertFalse(unknown.is_known)
            for convert in (int, bool, hex, lambda v: v.signed, lambda v: v == 0):
                with self.subTest(value=value, convert=convert), self.assertRaises(UnknownValue):
                    convert(unknown)
        for invalid in ("", "0b001", "0102", " "):
            with self.assertRaises(ValueError):
                Value(invalid)

    def test_bit_string_case_width_and_hashing(self):
        value = Value("10XZ")
        self.assertEqual(value.bits, "10xz")
        self.assertEqual(value, "10xZ")
        self.assertEqual("10Xz", value)
        self.assertEqual(value, Value("10xz"))
        self.assertNotEqual(value, "010XZ")
        self.assertNotEqual(Value("001"), "1")
        self.assertEqual(Value("001"), 1)
        with self.assertRaises(UnknownValue):
            _ = value == 0
        # Numeric and string comparison have distinct width rules.
        for sample in (value, Value("1")):
            with self.assertRaises(TypeError):
                hash(sample)

    def test_selection_is_immutable(self):
        params = {"N": 5, "ENABLED": True}
        design = Design("project.syl", top="Top", params=params)
        params["N"] = 2
        self.assertEqual(design.params["N"], 5)
        self.assertIn("ENABLED=true", design._command("sim"))
        with self.assertRaises(TypeError):
            design.params["N"] = 10
        for options in ({}, {"top": "A", "instance": "b.json"}, {"top": "A", "params": {"N": -1}}):
            with self.assertRaises(ValueError):
                Design("project.syl", **options)


def proof_report(**changes):
    return {
        "schema_version": 1, "mode": "prove", "top": "Top", "parameters": {},
        "depth": 16, "solver": "yices", "timeout_seconds": 60, "goal": None,
        "environment": {"hold_valid_and_payload_after_stall": []},
        "status": "proved", "out_dir": "result", "assertions": ["Top.assert[0]"],
        **changes,
    }


class PropertyTests(unittest.TestCase):
    def test_property_serialization(self):
        expr = port("q") == port("d").past()
        capture = check("delay", expr, enable=~port("stall").past())
        result = json.loads(properties_json((capture,), "prove"))
        self.assertEqual(
            result,
            {
                "schema_version": 1,
                "properties": [
                    {
                        "kind": "assert",
                        "name": "delay",
                        "expr": {"eq": [{"port": "q"}, {"past": {"port": "d"}}]},
                        "enable": {"not": {"past": {"port": "stall"}}},
                    }
                ],
            },
        )

    def test_formal_comparisons_require_explicit_integer_constants(self):
        q = port("q")
        for value in (0, 1, 17, 200, 1 << 80):
            for compare in (operator.eq, operator.ne):
                with self.subTest(value=value, compare=compare):
                    for a, b in ((q, value), (value, q)):
                        with self.assertRaisesRegex(TypeError, r"bits\(17, width=8\)"):
                            compare(a, b)
        for operand, expected in (
            (True, "1"), (False, "0"), ("001", "001"),
            (bits(17), "10001"), (bits(17, width=8), "00010001"),
        ):
            prop = check("compare", q == operand)
            doc = json.loads(properties_json((prop,), "prove"))
            self.assertEqual(doc["properties"][0]["expr"]["eq"][1], {"bits": expected})

    def test_property_mistakes_fail_early(self):
        design = Design("project.syl", "Top")
        a = port("a")
        with self.assertRaises(TypeError):
            _ = a and port("b")
        with self.assertRaises(TypeError):
            _ = a or port("b")
        with self.assertRaises(TypeError):
            design.prove(check("bad", "free text"))
        for name in ("bad.name", "1foo", "a" * 65, ""):
            with self.assertRaises(ValueError):
                design.prove(check(name, a))
        with self.assertRaises(ValueError):
            design.bmc(check("rule", a), assume("rule", a))
        with self.assertRaises(ValueError):
            design.prove(check("prev", a.past().past()))
        with self.assertRaises(ValueError):
            design.prove(cover("goal", a))
        with self.assertRaises(ValueError):
            design.cover(goal="y", stream="down")
        with self.assertRaises(ValueError):
            design.cover()
        with self.assertRaises(ValueError):
            bits(256, 8)
        with self.assertRaises(ValueError):
            bits("x")
        for _ in range(20):
            a = a | a
        with self.assertRaises(ValueError):
            design.prove(check("too_large", a))

    def test_solver_selection(self):
        for solver, options in (("yices", {}), ("z3", {"solver": "z3"})):
            report = json.dumps(proof_report(solver=solver))
            process = subprocess.CompletedProcess([], 0, report.encode(), b"")
            with patch("subprocess.run", return_value=process) as run:
                Design("project.syl", "Top").prove(**options).expect("proved")
            command = run.call_args.args[0]
            self.assertEqual(command[command.index("--solver") + 1], solver)

    def test_inconclusive_solver_verdicts_survive_nonzero_exit(self):
        design = Design("project.syl", "Top")
        for status in ("unknown", "timeout", "missing_tool", "error", "failed"):
            report = proof_report(
                status=status, out_dir="artifacts", native_replay={"status": "unavailable"}
            )
            process = subprocess.CompletedProcess([], 1, json.dumps(report).encode(), b"details")
            with patch("subprocess.run", return_value=process):
                result = design.prove().expect(status)
            self.assertEqual(result.diagnostics, "details")
            self.assertEqual(result.out_dir, Path.cwd() / "artifacts")
            self.assertIsNone(result.counterexample)
            with self.assertRaises(AssertionError):
                result.expect("proved")

    def test_inconsistent_formal_report_never_passes(self):
        for changes in (
            {"top": "Else"}, {"mode": "bmc"}, {"status": "bounded"}, {"schema_version": True},
            {"solver": "z3"}, {"depth": 8}, {"timeout_seconds": 5}, {"properties": {}},
            {"assertions": []}, {"native_replay": {"status": "reproduced"}}, {},
        ):
            report = json.dumps(proof_report(**changes))
            process = subprocess.CompletedProcess([], 0 if changes else 1, report.encode(), b"err")
            with patch("subprocess.run", return_value=process), self.assertRaises(ProtocolError):
                Design("project.syl", "Top").prove()

    def test_report_must_echo_the_selected_properties_and_constraints(self):
        design = Design("project.syl", "Top", params={"N": 1})
        rule = check("data", port("ready"))
        doc = json.loads(properties_json((rule,), "prove"))
        env = {"hold_valid_and_payload_after_stall": ["up"], "synchronous_reset": {"cycles": 2}}
        good = proof_report(
            properties=doc, assertions=["property.data"], environment=env, parameters={"N": 1}
        )

        def run(report):
            process = subprocess.CompletedProcess([], 0, json.dumps(report).encode(), b"details")
            with patch("subprocess.run", return_value=process):
                return design.prove(
                    rule, out_dir="result", reset_cycles=2, assume_stream=iter(["up"])
                )

        run(good).expect("proved")
        for change in (
            {"properties": None},
            {"properties": {**doc, "schema_version": True}},
            {"properties": json.loads(properties_json((check("data", ~port("ready")),), "prove"))},
            {"assertions": ["Top.assert[0]"]},
            {"parameters": {"N": True}},
            {"environment": {**env, "synchronous_reset": {"cycles": 1}}},
            {"environment": {**env, "hold_valid_and_payload_after_stall": []}},
            {"out_dir": "stale"},
        ):
            with self.subTest(change=change), self.assertRaises(ProtocolError):
                run({**good, **change})
        legacy = good.copy()
        del legacy["properties"]
        with self.assertRaises(ProtocolError):
            run(legacy)

    def test_relocated_top_requires_confirmation_by_the_same_design(self):
        with tempfile.TemporaryDirectory() as folder:
            cwd = Path(folder)
            (cwd / "saved_test.json").write_text(
                json.dumps({"top": "sample_test.Top", "parameters": {"W": "8"}})
            )
            design = Design("moved/sample_test.syl", instance="saved_test.json", cwd=cwd)
            top = "moved.sample_test.Top"
            report = proof_report(top=top, parameters={"W": 8})
            proved = subprocess.CompletedProcess([], 0, json.dumps(report).encode(), b"")
            for code, schema, selected in ((0, 1, "other.sample_test.Top"), (1, 1, top), (0, True, top)):
                data = json.dumps({"schema_version": schema, "top": selected})
                inspect = subprocess.CompletedProcess([], code, data.encode(), b"moved")
                with patch("subprocess.run", side_effect=[proved, inspect]) as run:
                    with self.assertRaises(ProtocolError):
                        design.prove()
                self.assertEqual(run.call_args.kwargs["cwd"], cwd)
                self.assertEqual(
                    run.call_args.args[0][1:],
                    ["inspect", "moved/sample_test.syl", "--instance", "saved_test.json", "--json"],
                )

    def test_coverage_must_report_the_requested_goal(self):
        report = proof_report(mode="cover", status="covered", goal={"kind": "output_high", "port": "x"})
        process = subprocess.CompletedProcess([], 0, json.dumps(report).encode(), b"")
        with patch("subprocess.run", return_value=process), self.assertRaises(ProtocolError):
            Design("project.syl", "Top").cover(goal="y")
