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
from constants_test import check_diagnostics, check_signal
from reference_test import Case, Word
from scalar_cases_test import CORPUS_SHA256, scalar_cases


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
