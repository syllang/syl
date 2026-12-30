"""Exercise a subprocess with stdin/stdout pipes even on error paths."""

from __future__ import annotations

import json
import sys
import tempfile
import threading
import unittest
from pathlib import Path

from syltest import Mismatch, ProtocolError, ReplayError, SessionTimeout, SylcError
from syltest._live import replay_session, simulate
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
TERMINAL = {
    "ok": False, "step": 1, "cycle": 0, "terminal": True,
    "error": {"phase": "expect", "code": "mismatch", "message": "expected x"},
}


def command(script, greeting=READY):
    code = f"print({json.dumps(greeting)!r})\n{script}"
    return [sys.executable, "-IBu", "-c", code]


def session(script, *, greeting=READY, record=None):
    return simulate(command(script, greeting), Path.cwd(), 5, record)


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
        script = f"import sys; input(); print({json.dumps(TERMINAL)!r}); sys.exit(1)"
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "test.jsonl"
            with self.assertRaisesRegex(AssertionError, "host check"):
                with session(script, record=path) as dut:
                    try:
                        dut.transaction()
                    except Mismatch:
                        raise AssertionError("host check")
            replayed = replay_session(command(script), Path.cwd(), 5, path)
            self.assertEqual(replayed.failure, TERMINAL["error"])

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


class FinishTests(unittest.TestCase):
    def check_ending(self, terminal, suffix, error):
        reply = TERMINAL if terminal else {"ok": True}
        script = (
            "import os, sys, time; input(); print('diagnostic', file=sys.stderr); "
            f"print({json.dumps(reply)!r}); {suffix}"
        )
        before = set(threading.enumerate())
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "test.jsonl"
            with self.assertRaises(error) as raised:
                with session(script, record=path) as dut:
                    channel = dut._channel
                    if error is SessionTimeout:
                        channel._timeout = 0.2
                    if terminal:
                        dut.transaction()
            self.assertIn("diagnostic", raised.exception.diagnostics)
            if terminal:
                self.assertIsInstance(raised.exception.__cause__, Mismatch)
            self.assertTrue(channel.closed)
            self.assertIsNotNone(channel._proc.poll())
            self.assertTrue(channel._proc.stdout.closed)
            self.assertTrue(channel._proc.stdin.closed)
            self.assertTrue(channel._stderr.closed)
            rows = [json.loads(line) for line in path.read_bytes().splitlines()]
            self.assertFalse(any("end" in row for row in rows))
            # A previously complete, matching trace must fail against this process too.
            rows = [HEADER]
            if terminal:
                rows.append({"request": REQUEST, "reply": TERMINAL})
            rows.append({"end": int(terminal)})
            path.write_bytes("".join(json.dumps(row) + "\n" for row in rows).encode())
            timeout = 0.5 if error is SessionTimeout else 5
            with self.assertRaises(ReplayError) as failed:
                replay_session(command(script), Path.cwd(), timeout, path)
            self.assertIsInstance(failed.exception.__cause__, error)
        leaked = [t for t in set(threading.enumerate()) - before if t.name.startswith("syltest")]
        self.assertEqual(leaked, [])

    def test_normal_close_requires_zero_and_terminal_requires_one(self):
        for terminal, code in ((False, 1), (True, 0), (True, 9)):
            with self.subTest(terminal=terminal, code=code):
                self.check_ending(terminal, f"sys.exit({code})", ProtocolError)

    def test_extra_json_or_single_trailing_byte_invalidates_both_endings(self):
        for terminal in (False, True):
            for tail in ('{"ok":true}\n', " "):
                with self.subTest(terminal=terminal, tail=tail):
                    suffix = f"sys.stdout.write({tail!r}); sys.exit({int(terminal)})"
                    self.check_ending(terminal, suffix, ProtocolError)

    def test_exit_and_eof_must_both_arrive_before_timeout(self):
        for terminal in (False, True):
            for suffix in ("time.sleep(60)", "os.close(1); time.sleep(60)"):
                with self.subTest(terminal=terminal, suffix=suffix):
                    self.check_ending(terminal, suffix, SessionTimeout)

    def test_failed_host_check_keeps_original_error_without_a_false_footer(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "test.jsonl"
            with self.assertRaisesRegex(AssertionError, "host failure"):
                with session('input(); print(\'{"ok":true}\'); print("unexpected")', record=path):
                    raise AssertionError("host failure")
            self.assertEqual([json.loads(line) for line in path.read_bytes().splitlines()], [HEADER])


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
