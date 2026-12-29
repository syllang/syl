"""Guard the independent reference and fail-closed replay used by the RTL gate."""

import collections
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import unittest

VALUES = Path(__file__).resolve().parent / "values"
sys.path.insert(0, str(VALUES))
from constants_test import ToolExit, check_diagnostics, check_signal
from reference_test import Case, Word
from scalar_cases_test import CORPUS_SHA256, scalar_cases
from wide_cases_test import wide_cases
from word_backends_test import check_batch, check_verilator, chunks, unsupported
from word_cost_test import measure, workload


class ConstantTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = scalar_cases()

    def test_canonical_inventory(self):
        data = b"".join(c.json_line().encode() for c in self.cases)
        self.assertEqual(hashlib.sha256(data).hexdigest(), CORPUS_SHA256)
        self.assertEqual(len({c.id for c in self.cases}), 1732)
        self.assertEqual(collections.Counter(c.code for c in self.cases), {
            None: 1586,
            "E_MIDDLE_SELECT_GUARD_REQUIRES_BIT": 108,
            "E_MIDDLE_LITERAL_OUT_OF_RANGE": 26,
            "E_MIDDLE_TYPE_MISMATCH": 10,
            "E_MIDDLE_INVALID_CONST_BINARY": 2,
        })

    def test_integer_contexts(self):
        values = {c.key: c.expected for c in self.cases}
        for key, pattern in {
            "nat_sub.top.explicit.direct": "00000000",
            "signed_sub.local.explicit.alias_id": "11111110",
            "uint_div.top.id": "10000000",
            "literal_rhs_div.local.inferred.direct": "00000000",
            "u_div.local.explicit.match.id": "00000000",
            "s_add.top.inferred.extend": "1111111110000000",
        }.items():
            self.assertEqual(values[key], pattern, key)

    def test_source_id_replay_and_empty_selection(self):
        cmd = [sys.executable, "-B", VALUES / "constants_test.py", "--dump", "--case"]
        row = json.loads(subprocess.check_output([*cmd, "e5817c95f4f2"]))
        self.assertEqual(row["key"], "nat_sub.top.explicit.direct")
        self.assertIn("const X: nat = 1 - 3", row["source"])
        bad = subprocess.run([*cmd, "missing"], capture_output=True, text=True)
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn("Unknown case", bad.stderr)

    def test_reference_wrap_and_checked_destinations(self):
        for signed, boundary, wrapped in [(True, 128, -128), (False, 256, 0)]:
            word = Word(8, signed)
            self.assertEqual(word.wrap(boundary), wrapped)
            self.assertEqual(word.wrap(wrapped - 1), boundary - 1)
            with self.assertRaises(ValueError):
                word.bits(boundary)
        for pattern, code in [(None, None), ("", None), ("x", None), ("0", "E_BAD")]:
            with self.assertRaises(ValueError):
                Case("invalid", "group", "source", pattern, code)

    def test_wrong_bits_and_missing_or_duplicated_output_fail(self):
        check_signal("Top cycles=0\nq=01\n", "01", "native")
        for output in ["", "q=1", "q=11", "q=x1", "q=0z", "q=01\nq=01", "q=01\nq="]:
            with self.assertRaisesRegex(ValueError, "Icarus"):
                check_signal(output, "01", "Icarus")

    def test_diagnostic_must_match_version_severity_count_and_code(self):
        entry = {"severity": "error", "code": "E_X"}

        def messages(*entries, version=1):
            return json.dumps(dict(schema_version=version, diagnostics=entries))

        check_diagnostics(messages(entry), "E_X")
        for text in [messages(), messages(entry, entry), messages(entry, version=2),
                     messages(dict(entry, severity="warning")), messages(dict(entry, code="E_Y"))]:
            with self.assertRaises(ValueError):
                check_diagnostics(text, "E_X")


class WordTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.by_key = {case.key: case for case in wide_cases()}

    def test_word_controls_and_limits(self):
        self.assertEqual(len(self.by_key), 519)
        codes = collections.Counter(c.code for c in self.by_key.values())
        self.assertEqual(codes, {None: 428, "E_MIDDLE_LITERAL_OUT_OF_RANGE": 64,
                                 "E_MIDDLE_INVALID_CONST_BINARY": 24,
                                 "E_SYNTAX_INTEGER_LITERAL": 1, "E_MIDDLE_CONST_WORD_LIMIT": 2})
        for width in (8, 63, 64, 65, 127, 128, 256):
            with self.subTest(width=width):
                def pattern(name):
                    return self.by_key[name.replace("W", str(width))].expected

                self.assertEqual(pattern("SInt<W>.top.id"), "1" * (width - 1) + "0")
                self.assertEqual(pattern("SInt<W>.local.wrap"), "1" + "0" * (width - 1))
                self.assertEqual(pattern("UInt<W>.top.mixed"), "0" * width)
                self.assertEqual(pattern("UInt<W>.top.extend"), "01" + "0" * (width - 1))
                self.assertEqual(pattern("SInt<W>.top.overshift"), "1" * width)
        self.assertEqual(self.by_key["SInt<8>.top.divide"].expected, "11101111")
        self.assertEqual(self.by_key["SInt<8>.top.remainder"].expected, "11111010")

    def test_each_limb_has_a_separate_observation(self):
        high = self.by_key["UInt<65>.top.direct"]
        low_chunk, high_chunk = chunks(high)
        self.assertIn("v[63:0]", low_chunk[1])
        self.assertEqual(low_chunk[2], 0)
        self.assertIn("v[64:64]", high_chunk[1])
        self.assertEqual(high_chunk[2], 1)
        for case in self.by_key.values():
            if case.expected:
                values = [value for _, _, value in chunks(case)]
                self.assertEqual(len(values), (len(case.expected) + 63) // 64)
                self.assertEqual(sum(v << (64 * i) for i, v in enumerate(values)), int(case.expected, 2))

    def test_selected_backend_and_complete_output_are_required(self):
        text = "Chunk backend=cpu-jit batch=1 cycles=1 seed=0 digest=1\n"
        check_batch(text, "cpu-jit", "Chunk", 1)
        for bad in (text + text, text.replace("cpu-jit", "cpu-ref"), text.replace("digest=1", "digest=0")):
            with self.assertRaises(ValueError):
                check_batch(bad, "cpu-jit", "Chunk", 1)
        case = self.by_key["SInt<65>.top.distinct"]
        line = f"q_{case.id}=0\n"
        check_verilator([case], line)
        for bad in ("", line + line, f"q_{case.id}=x"):
            with self.assertRaises(ValueError):
                check_verilator([case], bad)

    def test_only_known_cuda_limits_are_classified_as_unsupported(self):
        def failure(message, code="E_SIM"):
            diagnostic = {"code": code, "message": message, "severity": "error"}
            stderr = json.dumps({"schema_version": 1, "diagnostics": [diagnostic]})
            return ToolExit(subprocess.CompletedProcess([], 1, "", stderr), 0)

        reason = "wide unsliced expression on SignalId(2)"
        self.assertTrue(unsupported(failure(reason), "gpu-cuda"))
        self.assertFalse(unsupported(failure(reason), "cpu-jit"))
        self.assertFalse(unsupported(failure(reason, "E_OTHER"), "gpu-cuda"))
        self.assertFalse(unsupported(failure("wrong digest"), "gpu-cuda"))

    def test_benchmark_checks_each_lane_in_packed_order(self):
        source, expected = workload(8, 3)
        self.assertEqual(source.count("hold(A - "), 3)
        self.assertEqual(expected, "011111100111111110000000")

    def test_isolated_benchmark_checks_results_and_process_status(self):
        if sys.platform not in ("linux", "darwin"):
            cmd = [sys.executable, "-B", VALUES / "word_cost_test.py", sys.executable]
            result = subprocess.run(cmd, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("requires Linux or macOS", result.stderr)
            return
        cmd = [sys.executable, "-I", "-S", "-c"]
        good = [*cmd, 'print("q=101")']
        result = measure(good, VALUES, "101")
        self.assertGreater(result["peak_rss_bytes"], 0)
        self.assertGreater(result["wall_ns"], 0)
        with self.assertRaisesRegex(ValueError, "expected q"):
            measure(good, VALUES, "111")
        with self.assertRaisesRegex(ValueError, "exited 17"):
            measure([*cmd, "raise SystemExit(17)"], VALUES, "101")
