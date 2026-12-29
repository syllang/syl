"""Offline evidence and reset grading. All UART data here is a fixture."""

import contextlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import board_evidence as evidence
import board_observation as observation
from board_results import (
    ARTIFACTS,
    ECP,
    ICE,
    RECORDS,
    TOOLS,
    canonical,
    digest,
    read_json,
    route_result,
    simulation_result,
)

UART = b"".join(b"SY" + bytes([n % 256, 255 - n % 256]) for n in range(RECORDS))
TIME = "2026-01-03T00:00:00Z"


def fixture(bundle):
    """Small parser fixture for the CLI. This does not run the hardware tools."""
    run = bundle / "run-1"
    run.mkdir(parents=True)
    for name in ARTIFACTS[ICE]:
        (run / name).write_bytes(b"fixture")
    for name in ("board.toml", "icebreaker.pcf"):
        shutil.copyfile(ROOT / "examples/boards/icebreaker" / name, run / name)
    (run / "routed.asc").write_text(".device 5k\n")
    (run / "rtl-uart.bin").write_bytes(UART)
    (run / "flow.log").write_text(
        "PASS IcebreakerLogger native startup and readback\n"
        "PASS IcebreakerLogger 2048 records starting at sequence 0\n"
        "PASS IcebreakerLogger iCE40 synthesis\n"
        "PASS IcebreakerLogger mapped cold start\n"
        "PASS IcebreakerLogger route and bitstream round trip\n"
    )
    route = {
        "critical_paths": [{"from": "posedge clk"}],
        "fmax": {"clk": {"constraint": 12, "achieved": 20}},
        "utilization": {"SB_IO": {"used": 5, "available": 10},
                        "ICESTORM_LC": {"used": 3, "available": 10}},
    }
    (run / "route.json").write_text(canonical(route))
    tools = {name: {"version": None if name == "icepack" else "fixture", "sha256": "0" * 64}
             for name in TOOLS[ICE]}
    doc = evidence.document(bundle, ICE, evidence.source_hashes(ICE), tools, None, 1, 0)
    (bundle / "evidence.json").write_text(canonical(doc))
    return run


class BoardEvidenceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.bundle = self.work / "base"
        self.run1 = fixture(self.bundle)
        self.manifest = self.bundle / "evidence.json"
        self.sha = digest(self.manifest)

    def cli(self, *cmd, error=None):
        # Verify and import must not need git, a compiler, or any EDA tools.
        result = subprocess.run([sys.executable, "-B", ROOT / "scripts/board_evidence.py", *cmd],
                                env=dict(os.environ, PATH=""), cwd=self.work,
                                check=False, text=True, capture_output=True)
        if error is None:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertNotIn("Traceback", result.stderr)
            self.assertIn(error, result.stderr)
        return result.stdout

    def save(self, event="power-on", *, when=TIME, raw=UART, error=None):
        capture = self.work / event
        source = self.work / "input.bin"
        source.write_bytes(raw)
        self.cli("capture", capture, "--raw", source, "--trigger", event, "--observed-at", when,
                 "--board-id", "test-fixture", "--image", self.run1 / "logger.bin", error=error)
        return capture

    def test_no_board_for_a_simulation_or_two_replayed_captures(self):
        self.cli("verify", self.bundle, "--expect-sha256", self.sha, "--check-sources")
        first = self.save()
        second = self.save("button-release", when="2026-01-03T00:00:10Z")
        dest = self.work / "imported"
        self.cli("import", self.bundle, dest, first, second, "--expect-sha256", self.sha)
        self.assertEqual(digest(self.manifest), self.sha)
        for path in (self.bundle, dest):
            self.assertEqual(evidence.verify(path)["board"]["status"], "unverified")
            self.cli("verify", path, "--require-board", error="physical reset evidence incomplete")
        self.assertEqual((dest / "observation-1/uart.bin").read_bytes(), UART)
        (dest / "observation-1/uart.bin").write_bytes(UART[:-1])
        self.cli("verify", dest, error="UART digest mismatch")

    def test_incomplete_capture_retained_and_rejected_after_import(self):
        first = self.save(raw=UART[:-1], error="truncated")
        self.assertEqual((first / "uart.bin").read_bytes(), UART[:-1])
        dest = self.work / "bad"
        self.cli("import", self.bundle, dest, first, error="failed UART observation")
        self.cli("verify", dest, error="failed UART observation")
        self.assertIn("truncated", evidence.verify(dest)["board"]["records"][0]["serial_error"])

    def test_fails_on_unexpected_start_or_trailing_bytes(self):
        self.save(raw=UART[4:] + UART[:4], error="expected sequence 0")
        self.save("button-release", raw=UART + b"!", error="extra bytes")

    def test_rejects_reused_event_wrong_image_and_overwrite(self):
        first = self.save()
        dest = self.work / "copy"
        self.cli("import", self.bundle, dest, first, first, error="repeated observation time")
        self.cli("import", self.bundle, self.bundle / "child", first, error="output inside input")
        self.cli("import", self.bundle, self.bundle, first, error="output inside input")
        self.cli("import", self.bundle, first, first, error="output inside input")
        self.cli("build", ICE, first, error="output already exists")
        record = read_json(first / "capture.json")
        (first / "capture.json").write_text(canonical({**record, "image_sha256": "0" * 64}))
        self.cli("import", self.bundle, dest, first, error="differs from the routed bitstream")
        self.assertFalse(dest.exists())

    def test_requires_a_separate_trust_anchor_and_optional_source_check(self):
        self.cli("verify", self.bundle, "--expect-sha256", "0" * 64, error="manifest SHA-256 mismatch")
        data = read_json(self.manifest)
        data["inputs_sha256"]["Cargo.lock"] = "0" * 64
        self.manifest.write_text(canonical(data))
        self.cli("verify", self.bundle, "--check-sources", error="sources differ")

    def test_recalculates_timing_and_repeatability_from_each_run(self):
        data = read_json(self.manifest)
        self.assertEqual(data["repeatability"]["status"], "single")
        run2 = self.bundle / "run-2"
        shutil.copytree(self.run1, run2)
        data["runs"] *= 2
        data["repeatability"]["status"] = "identical"
        self.manifest.write_text(canonical(data))
        evidence.verify(self.bundle)
        route = read_json(run2 / "route.json")
        for key, value in (("constraint", 1), ("achieved", 11)):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "timing check"):
                amended = {**route["fmax"]["clk"], key: value}
                (run2 / "route.json").write_text(canonical({**route, "fmax": {"clk": amended}}))
                evidence.verify(self.bundle)
        (run2 / "route.json").write_text(canonical(route))
        (run2 / "logger.bin").write_bytes(b"changed")
        self.cli("verify", self.bundle, error="digest mismatch for run-2/logger.bin")
        updated = evidence.document(self.bundle, ICE, data["inputs_sha256"], data["tools"], None, 2, 0)
        self.assertEqual(updated["repeatability"]["differences"], ["logger.bin"])
        self.manifest.write_text(canonical(updated))
        self.cli("verify", self.bundle, error="independent results differ")

    def test_rejects_changed_pinout_even_if_local_hashes_are_rewritten(self):
        path = self.run1 / "icebreaker.pcf"
        path.write_bytes(path.read_bytes().replace(b"tx 9", b"tx 8"))
        data = read_json(self.manifest)
        data["inputs_sha256"][data["profile"]["constraints"]] = digest(path)
        data["runs"][0]["files_sha256"][path.name] = digest(path)
        self.manifest.write_text(canonical(data))
        self.cli("verify", self.bundle, error="pin assignments")

    def test_rejects_skipped_checks_and_corrupt_stream(self):
        log = self.run1 / "flow.log"
        original = log.read_text()
        for text in ("SKIP test", "ERROR: error", "FATAL:"):
            log.write_text(original + text)
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, "skipped"):
                evidence.verify(self.bundle)
        log.write_text(original)
        (self.run1 / "rtl-uart.bin").write_bytes(UART[:-1] + b"x")
        self.cli("verify", self.bundle, error="bad complement")

    def test_rejects_false_grades_duplicate_keys_and_links(self):
        data = read_json(self.manifest)
        for key, value in (("schema_version", True), ("board", {"records": [], "status": "pass"}),
                           ("command", ["sh"]), ("extra", "field")):
            self.manifest.write_text(canonical({**data, key: value}))
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "manifest differs"):
                evidence.verify(self.bundle)
        self.manifest.write_text('{"target":"icebreaker","target":"ecp5"}')
        self.cli("verify", self.bundle, error="duplicate target")
        self.manifest.write_text(canonical(data))
        (self.run1 / "other").write_bytes(b"data")
        self.cli("verify", self.bundle, error="unexpected or missing")
        (self.run1 / "other").unlink()
        image = self.run1 / "logger.bin"
        image.unlink()
        image.symlink_to(self.manifest)
        self.cli("verify", self.bundle, error="expected a regular file")

    def test_reset_grading_in_memory_only(self):
        # Test the operator rules without manufacturing any board report.
        a = {"origin": "operator", "observed_at": TIME, "board_id": "unit-test",
             "image_sha256": self.sha, "trigger": "power-on", "serial_error": None}
        b = dict(a, trigger="button-release", observed_at="2026-01-03T00:00:01Z")
        for records, expected in (([a], "incomplete"), ([a, b], "operator_reported_pass"),
                                  ([a, dict(b, serial_error="truncated")], "operator_reported_failure")):
            self.assertEqual(observation.observations(ICE, records, self.sha)["status"], expected)
        for other in (dict(b, board_id="second"), dict(b, origin="fixture"),
                      dict(b, observed_at="2026-01-03T00:00:00.0Z")):
            with self.assertRaises(ValueError):
                observation.observations(ICE, [a, other], self.sha)
        with self.assertRaisesRegex(ValueError, "package-only"):
            observation.observations(ECP, [a, b], self.sha)

    def test_ecp5_requires_device_pins_and_a_timed_internal_clock(self):
        route = read_json(self.run1 / "route.json")
        route["utilization"] = {"TRELLIS_IO": {"used": 13, "available": 20},
                                "DP16KD": {"used": 2, "available": 10}}
        (self.run1 / "route.json").write_text(canonical(route))
        config = self.run1 / "route.config"
        device = ".device LFE5U-25F\n.comment Part: LFE5U-25F-6CABGA381\n"
        config.write_text(device)
        self.assertEqual(route_result(ECP, self.run1)["estimated_mhz"], 20)
        config.write_text(device.replace("-6CABGA381", "-7CABGA381"))
        with self.assertRaisesRegex(ValueError, "package"):
            route_result(ECP, self.run1)
        config.write_text(device)
        route["utilization"]["TRELLIS_IO"]["used"] = 12
        (self.run1 / "route.json").write_text(canonical(route))
        with self.assertRaisesRegex(ValueError, "utilization"):
            route_result(ECP, self.run1)

    def test_ecp5_requires_two_matching_boot_logs_and_data_from_the_lowered_tx(self):
        boot = "PASS Rv32Soc firmware retired=50 uart_stalls=20 active_clocks=100\n"
        text = ("PASS deterministic firmware and linker limits\nPASS Rv32Bus\n"
                "PASS Rv32Soc ROM fault\nPASS Rv32Pins ECP5 synthesis\n"
                "PASS Rv32Pins gpio=54 passed=1 frames=20 clocks/bit=104\n"
                "tx=1\ngpio=01010100\nhalted=1\nexit_valid=1\nexit_code=" + "0" * 32 +
                "\nPASS Rv32Soc native four-state boot\n")
        log = self.work / "flow.log"
        tx = self.work / "lowered-uart.bin"
        tx.write_bytes(b"Syl RV32IM 00587354\n")
        (self.work / "firmware.hex").write_bytes(b"00000000\n" * 1024)
        for bad in (boot + text, boot + boot.replace("=20", "=21") + text,
                    boot * 2 + text.replace("halted=1", "halted=0")):
            log.write_text(bad)
            with self.assertRaises(ValueError):
                simulation_result(ECP, self.work)
        log.write_text(boot * 2 + text)
        self.assertEqual(simulation_result(ECP, self.work)["retired"], 50)
        tx.write_bytes(b"Syl RV32IM 00587300\n")
        with self.assertRaisesRegex(ValueError, "UART"):
            simulation_result(ECP, self.work)

    def test_receiver_preserves_partial_timeout_and_stops_at_record_boundary(self):
        def timeout(*_):
            yield UART[:77]
            raise TimeoutError

        with patch.object(observation, "serial_port", return_value=contextlib.nullcontext(1)), \
             contextlib.redirect_stderr(io.StringIO()):
            with patch.object(observation, "serial_blocks", timeout):
                self.assertEqual(observation.collect("fixture", 1), UART[:77])
            with patch.object(observation, "serial_blocks", return_value=(UART[:3], UART[3:] + b"SY")):
                self.assertEqual(observation.collect("fixture", 1), UART)


if __name__ == "__main__":
    unittest.main()
