"""The Python API guards boundaries even before invoking a simulator or solver."""

from __future__ import annotations

import json
import subprocess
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

    def test_inconclusive_solver_verdicts_survive_nonzero_exit(self):
        design = Design("project.syl", "Top")
        for status in ("unknown", "timeout", "missing_tool", "error", "failed"):
            report = {
                "schema_version": 1, "mode": "prove", "top": "Top", "status": status,
                "out_dir": "artifacts", "native_replay": {"status": "unavailable"},
            }
            process = subprocess.CompletedProcess([], 1, json.dumps(report).encode(), b"details")
            with patch("subprocess.run", return_value=process):
                result = design.prove().expect(status)
            self.assertEqual(result.diagnostics, "details")
            self.assertEqual(result.out_dir, Path.cwd() / "artifacts")
            self.assertIsNone(result.counterexample)
            with self.assertRaises(AssertionError):
                result.expect("proved")

    def test_inconsistent_formal_report_never_passes(self):
        base = {
            "schema_version": 1, "mode": "prove", "top": "Top",
            "status": "proved", "out_dir": "result",
        }
        for changes in ({"top": "Else"}, {"mode": "bmc"}, {"status": "bounded"}, {"schema_version": True}, {}):
            report = json.dumps({**base, **changes})
            process = subprocess.CompletedProcess([], 0 if changes else 1, report.encode(), b"err")
            with patch("subprocess.run", return_value=process), self.assertRaises(ProtocolError):
                Design("project.syl", "Top").prove()
