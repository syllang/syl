"""Exercise a subprocess with stdin/stdout pipes even on error paths."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

from syltest import Mismatch, ProtocolError, ReplayError, SessionTimeout, SylcError
from syltest._live import simulate
from syltest._record import replay

READY = {
    "schema_version": 1,
    "event": "ready",
    "top": "Wire",
    "ports": [],
    "source_sha256": "a" * 64,
    "memory_sha256": "b" * 64,
    "strict_unique": False,
    "fail_on_x": False,
}
HEADER = {"kind": "syltest.session", "schema_version": 1, "ready": READY}
REQUEST = {"op": "step"}
REPLY = {"ok": True, "step": 1, "cycle": 0, "values": {}}
ROW = {"request": REQUEST, "reply": REPLY}


def session(script, *, greeting=READY, record=None):
    code = f"print({json.dumps(greeting)!r})\n{script}"
    return simulate([sys.executable, "-IBu", "-c", code], Path.cwd(), 5, record)


class TransportTests(unittest.TestCase):
    def test_hanging_child_is_stopped(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "test.jsonl"
            with session("input(); import time; time.sleep(60)", record=path) as dut:
                # Set the short deadline only after successful startup on loaded machines.
                dut._channel._timeout = 0.25
                with self.assertRaises(SessionTimeout):
                    dut.transaction()
            with self.assertRaises(SylcError):
                dut.transaction()
            with self.assertRaises(ReplayError):
                replay(path, HEADER, lambda req: REPLY)

    def test_terminal_reply_keeps_footer_when_host_reraises(self):
        reply = {
            "ok": False, "step": 1, "cycle": 0, "terminal": True,
            "error": {"phase": "expect", "code": "mismatch", "message": "expected x"},
        }
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "test.jsonl"
            with self.assertRaisesRegex(AssertionError, "host check"):
                with session(f"input(); print({json.dumps(reply)!r})", record=path) as dut:
                    try:
                        dut.transaction()
                    except Mismatch:
                        raise AssertionError("host check")
            self.assertEqual(replay(path, HEADER, lambda req: reply).failure, reply["error"])

    def test_reject_malformed_greeting(self):
        for change in ({"event": "unknown"}, {"fail_on_x": 0}, {"ports": {}}, {"source_sha256": ""}):
            with self.subTest(change=change), self.assertRaises(ProtocolError):
                with session("input()", greeting={**READY, **change}):
                    self.fail("expected greeting rejection")

    def test_unexpected_exit_retains_diagnostics(self):
        with self.assertRaises(SylcError) as problem:
            with session("import sys; input(); sys.stderr.write('out' * 100000); sys.exit(9)") as dut:
                dut.transaction()
        self.assertEqual(problem.exception.exit_code, 9)
        self.assertTrue(problem.exception.diagnostics.endswith("out"))
        self.assertLessEqual(len(problem.exception.diagnostics), 65536)

    def test_reply_shape_and_step_counter(self):
        for reply in (
            "[]", "hello", '{"ok":true,"ok":false}', '{"ok":NaN}',
            json.dumps({**REPLY, "step": 2}), json.dumps({**REPLY, "cycle": False}),
            json.dumps({**REPLY, "values": {"extra": "01"}}),
            json.dumps({**REPLY, "logs": "not an array"}),
            json.dumps({**REPLY, "warnings": {}}),
            json.dumps({
                "ok": False, "step": 1, "cycle": 0, "terminal": False,
                "error": {"phase": "validate", "code": "invalid", "message": "bad input"},
            }),
        ):
            with self.subTest(reply=reply), self.assertRaises(ProtocolError):
                with session(f"input(); print({reply!r})") as dut:
                    dut.transaction()

    def test_close_error_does_not_replace_test_failure(self):
        with self.assertRaisesRegex(AssertionError, "original"):
            with session("input(); print('unexpected')"):
                raise AssertionError("original")
        with self.assertRaises(ProtocolError):
            with session("input(); print('unexpected')"):
                pass


class ReplayTests(unittest.TestCase):
    def test_exact_json_types_and_completion(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "record.jsonl"

            def verify(data):
                path.write_bytes(data.encode())
                return replay(path, HEADER, lambda req: REPLY)

            text = "".join(json.dumps(row) + "\n" for row in (HEADER, ROW, {"end": 1}))
            self.assertEqual(verify(text).requests, 1)
            for malformed in (
                text.replace('"end": 1', '"end": true'),
                text.replace('"cycle": 0', '"cycle": false'),
                text.replace('"ok": true', '"ok": 1'),
                text.replace('"ok": true', '"ok": true, "ok": true'),
                text.replace('"fail_on_x": false', '"fail_on_x": 0'),
                text.replace('"op": "step"', '"op": "close"'),
                text.replace('"end": 1', '"end": 9'),
                text.replace('"reply":', '"extra": 1, "reply":'),
                text[:-1], text + "\n", "", text + "junk",
            ):
                with self.subTest(data=malformed), self.assertRaises(ReplayError):
                    verify(malformed)

    def test_recoverable_or_nonfinal_failure_is_not_replayable(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "record.jsonl"
            for terminal in (True, False):
                reply = {"ok": False, "terminal": terminal, "error": {"code": "invalid"}}
                row = {"request": REQUEST, "reply": reply}
                rows = [HEADER, row, row, {"end": 2}]
                path.write_bytes("".join(json.dumps(obj) + "\n" for obj in rows).encode())
                with self.assertRaises(ReplayError):
                    replay(path, HEADER, lambda req: reply)
