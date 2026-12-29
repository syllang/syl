"""The running Syl simulator is the only source of samples in this suite."""

from __future__ import annotations

import json
import os
import random
import subprocess
import tempfile
import unittest
from collections import deque
from pathlib import Path

from syltest import (
    AssertionFailed,
    Design,
    Mismatch,
    ReplayError,
    SimulationError,
    SylcError,
    UnknownValue,
    WaitTimeout,
)

ROOT = Path(__file__).resolve().parents[3]
SKID = ROOT / "examples/formal/checked_skid.syl"
FAULT = ROOT / "examples/verification/backpressure_test.syl"
FIXTURE = Path(__file__).with_name("register_test.syl")


class RealSimTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.cwd = Path(directory.name)
        self.skid = Design(SKID, "CheckedSkid", cwd=self.cwd)

    def test_hierarchical_names_and_phases(self):
        with self.skid.sim() as dut:
            self.assertEqual(dut.top, "CheckedSkid")
            self.assertTrue(dut.ports["clk"].clock)
            self.assertEqual(dut.ports["rst"].reset, "high")
            self.assertEqual(dut.buffered.head.info.path, "CheckedSkid.buffered.head")
            self.assertEqual(dut.buffered.head.info.kind, "register")
            self.assertTrue(dut.buffered.head.info.source["uri"].endswith("skid.syl"))
            self.assertEqual(dut.describe("up_payload").path, "CheckedSkid.up.payload")
            self.assertEqual(dut.ports["up_payload"].width, 8)
            self.assertNotIn("up.payload", dut.ports)
            self.assertEqual(dut.up.payload.info, dut.describe("up_payload"))
            self.assertEqual(dut.steps, 0)
            self.assertEqual(dut.buffered.head.peek().bits, "xxxxxxxx")
            self.assertEqual(int(dut.steps), 1)
            with self.assertRaises(UnknownValue):
                int(dut.buffered.head.peek())
            self.assertEqual(dut.steps, 1)

            dut.reset(drive={"down.ready": 0, "up.valid": 0, "up.payload": 0})
            dut.up.valid.poke(True)
            dut.up.payload.poke(17)
            dut.step()
            dut.poke(up_payload=34)
            before = dut.read("buffered.full", "buffered.tail", "buffered.push")
            self.assertEqual(before, {"buffered.full": 0, "buffered.tail": 0, "buffered.push": 1})
            after = dut.step(
                read=["buffered.full", "buffered.tail", "buffered.push"],
                expect={"CheckedSkid.buffered.head": 17, "up_ready": 0},
            )
            self.assertEqual(after, {"buffered.full": 1, "buffered.tail": 34, "buffered.push": 0})
            dut["buffered.$local.valid"].expect(1)
            dut.down.payload.expect(17)
            self.assertEqual(dut.cycle, 3)
            self.assertEqual(dut.down.valid.wait_until(timeout=0), 0)
            dut.poke(up_valid=False, down_ready=True)
            self.assertEqual(dut.wait_until("down.valid", 0, timeout=2), 2)
            self.assertEqual(dut.cycle, 5)

    def test_discover_signals(self):
        with self.skid.sim() as dut:
            items = list(dut.signals("buffered.", page_size=2))
            self.assertEqual(items, list(dut.signals("CheckedSkid.buffered.")))
            paths = {item.path for item in items}
            self.assertIn("CheckedSkid.buffered.head", paths)
            self.assertIn("CheckedSkid.buffered.valid", paths)
            self.assertIn("CheckedSkid.buffered.$local.valid", paths)
            self.assertEqual(len(paths), len(items))
            self.assertEqual(list(dut.signals("absent")), [])
            self.assertEqual(dut.steps, 0)

    def test_seeded_stalls_against_a_queue(self):
        rng = random.Random(0x5A17)
        queue = deque()
        sent = received = stalls = 0
        with self.skid.sim(record="seeded.jsonl") as dut:
            dut.reset()
            pending = None
            for _ in range(200):
                if pending is None and rng.randrange(4):
                    pending = rng.getrandbits(8)
                ready = rng.getrandbits(1)
                dut.poke(up_valid=pending is not None, up_payload=pending or 0, down_ready=ready)
                pins = dut.read("up_ready", "down_valid", "down_payload")
                self.assertEqual(pins["up_ready"], len(queue) < 2)
                self.assertEqual(pins["down_valid"], bool(queue))
                if pins["down_valid"]:
                    self.assertEqual(pins["down_payload"], queue[0])
                    if ready:
                        queue.popleft()
                        received += 1
                    else:
                        stalls += 1
                if pending is not None and pins["up_ready"]:
                    queue.append(pending)
                    pending = None
                    sent += 1
                dut.step(expect={"buffered.full": len(queue) == 2})
            dut.poke(up_valid=0, down_ready=1)
            while queue:
                dut.down.payload.expect(queue.popleft())
                dut.step()
                received += 1
            dut.down.valid.expect(0)
            cycles = dut.cycle
        self.assertGreater(stalls, 20)
        self.assertGreater(sent, 20)
        self.assertEqual(sent, received)
        self.assertEqual(self.skid.replay_session("seeded.jsonl").cycle, cycles)

    def test_active_low_wide_and_unknown_values(self):
        for width in (65, 129, 256):
            with self.subTest(width=width):
                design = Design(FIXTURE, "Sample", params={"W": width})
                with design.sim() as dut:
                    self.assertEqual(dut.ports["rst_n"].reset, "low")
                    dut.reset(2)
                    self.assertEqual(dut.cycle, 2)
                    dut.expect(q=0, rst_n=1)
                    word = (1 << (width - 1)) | 15
                    sample = dut.transaction(
                        drive={"d": word}, clocks=["clk"], read=["q", "stored"]
                    )
                    self.assertEqual(int(sample["q"]), word)
                    self.assertEqual(sample["stored"].width, width)
                    self.assertEqual(sample["stored"].signed, word - (1 << width))
                    unknown = "zx" + "1" * (width - 2)
                    dut.step(drive={"d": unknown}, expect={"q": unknown})
                    self.assertEqual(dut.q.peek().bits, unknown)
                    with self.assertRaises(UnknownValue):
                        bool(dut.q.peek())
                    dut.reset()
                    dut.q.expect(0)

    def test_known_guard_and_named_wait_across_unknown_samples(self):
        for named in (True, False):
            with self.subTest(named=named), self.skid.sim() as dut:
                dut.poke(rst=1, up_valid=0, up_payload=0, down_ready=0)
                self.assertFalse(dut.down.payload.peek().is_known)
                if named:
                    waited = dut.wait_until("down_payload", 0, timeout=1)
                else:
                    waited = dut.wait_until(
                        lambda d: (word := d.down.payload.peek()).is_known and word == 0,
                        timeout=1,
                    )
                self.assertEqual(waited, 1)
                dut.poke(rst=0, up_valid=1, up_payload=34)
                self.assertEqual(dut.wait_until("down_payload", 34, timeout=1), 1)

    def test_literal_unknown_bits_keep_their_width(self):
        with Design(FIXTURE, "Wire").sim() as dut:
            dut.d.poke("10XZ")
            dut.q.expect("10Xz")
            self.assertEqual(dut.q.peek(), "10xZ")
            self.assertEqual(dut.q.wait_until("10XZ", timeout=0), 0)
            self.assertNotEqual(dut.q.peek(), "0XZ")
            with self.assertRaises(SimulationError):
                dut.q.expect("0XZ")
            dut.d.poke(1)
            dut.q.expect("1")
            self.assertEqual(dut.q.peek(), "0001")
            self.assertNotEqual(dut.q.peek(), "1")

    def test_clock_free_async_reset_uses_declared_polarity(self):
        sync = Design(ROOT / "examples/std/cdc.syl", "Sync2FFAsyncLow", cwd=self.cwd)
        with sync.sim(record="async.jsonl") as dut:
            dut.reset(cycles=0, drive={"async_in": 1})
            self.assertEqual((dut.steps, dut.cycle), (2, 0))
            self.assertEqual(
                dut.read("dst_rst_n", "async_in", "stage1", "stage2", "sync_out"),
                {"dst_rst_n": 1, "async_in": 1, "stage1": 0, "stage2": 0, "sync_out": 0},
            )
            dut.step(expect={"stage1": 1, "sync_out": 0})
            dut.step(expect={"sync_out": 1})
            dut.reset(0, clock=())
            self.assertEqual(dut.sync_out.peek(), 0)
            self.assertEqual((dut.steps, dut.cycle), (6, 2))
        rows = [json.loads(row) for row in (self.cwd / "async.jsonl").read_bytes().splitlines()]
        self.assertEqual(rows[1]["request"]["drive"], {"dst_rst_n": "0", "async_in": "1"})
        self.assertEqual(rows[2]["request"]["drive"], {"dst_rst_n": "1"})
        self.assertEqual(rows[1]["request"]["clocks"], [])
        self.assertEqual(rows[2]["request"]["clocks"], [])
        replayed = sync.replay_session("async.jsonl")
        self.assertEqual((replayed.steps, replayed.cycle), (6, 2))

    def test_clock_free_reset_does_not_sample_synchronous_registers(self):
        with Design(FIXTURE, "Pair").sim() as dut:
            dut.step(clock=["a", "b"], drive={"ra": 0, "rb": 0, "da": 1, "db": 1})
            with self.assertRaisesRegex(ValueError, "single reset"):
                dut.reset(cycles=0)
            dut.reset(cycles=0, signal="ra", drive={"da": 0, "db": 0})
            self.assertEqual((dut.steps, dut.cycle), (3, 1))
            self.assertEqual(
                dut.read("ra", "rb", "qa", "qb"), {"ra": 0, "rb": 0, "qa": 1, "qb": 1}
            )
            dut.step(clock="a", expect={"qa": 0, "qb": 1})

    def test_invalid_reset_and_aliases_apply_no_partial_drive(self):
        with self.skid.sim() as dut:
            dut.reset(drive={"up.valid": 0, "up.payload": 17, "down.ready": 1})
            before = dut.read("rst", "up.valid", "up.payload", "down.ready", "buffered.head")
            at = (dut.steps, dut.cycle)
            for count in (False, True, -1, 0.0, 100001):
                with self.subTest(count=count), self.assertRaises(ValueError):
                    dut.reset(count)
            for clock in ("clk", ["clk"], iter(["clk"])):
                with self.assertRaises(ValueError):
                    dut.reset(0, clock=clock, drive={"up.payload": 34})
            for count in (0, 1):
                for conflict in ("rst", "CheckedSkid.rst"):
                    with self.subTest(count=count, conflict=conflict), self.assertRaises(ValueError):
                        dut.reset(count, drive={
                            "up.valid": 1, "up.payload": 34, "down.ready": 0, conflict: 0,
                        })
            with self.assertRaises(ValueError):
                dut.reset(0, drive={"up.payload": 34, "up_payload": 35, "down.ready": 0})
            for count in (0, True, False):
                with self.assertRaises(ValueError):
                    dut.step(count)
            self.assertEqual((dut.steps, dut.cycle), at)
            self.assertEqual(dut.read(*before), before)
            dut.reset(0, drive={"up.valid": 1, "up.payload": 34, "down.ready": 0})
            self.assertEqual(dut.rst.peek(), 0)
            dut.step(expect={"buffered.head": 34})

    def test_dual_clock_and_no_clock(self):
        with Design(FIXTURE, "Pair").sim() as dut:
            with self.assertRaisesRegex(ValueError, "single clock"):
                dut.step()
            with self.assertRaisesRegex(ValueError, "single reset"):
                dut.reset()
            dut.transaction(drive={"ra": 1, "rb": 1}, clocks=["a", "b"])
            dut.poke(ra=0, rb=0, da=1, db=1)
            dut.step(clock="a", expect={"qa": 1, "qb": 0})
            dut.step(clock="b", expect={"qa": 1, "qb": 1})
            dut.step(5, clock=["a", "b"], drive={"da": 0, "db": 0}, expect={"qa": 0, "qb": 0})
            self.assertEqual(dut.cycle, 8)
            dut.reset(signal="ra", clock="a")
        with Design(FIXTURE, "Wire").sim() as dut:
            dut.poke("d", 0b1010)
            dut.q.expect(10)
            self.assertEqual(dut.cycle, 0)
            with self.assertRaisesRegex(ValueError, "single clock"):
                dut.step()

    def test_rejection_does_not_apply_a_partial_drive(self):
        with self.skid.sim(record="rejected.jsonl") as dut:
            dut.reset(drive={"up_valid": 0, "up_payload": 0, "down_ready": 0})
            at = dut.steps
            for bad in (
                {"drive": {"up_valid": 1, "up_payload": 256}},
                {"drive": {"up_valid": 1, "up_payload": "x"}},
                {"drive": {"buffered.head": 1}},
                {"drive": {"down_valid": 1}},
                {"drive": {"clk": 1}},
                {"clocks": ["clk", "clk"]},
                {"read": ["up_valid", "up_valid"]},
                {"expect": {"buffered.missing": 0}},
            ):
                with self.subTest(bad=bad), self.assertRaises(SimulationError) as cm:
                    dut.transaction(**bad)
                self.assertFalse(cm.exception.terminal)
                self.assertEqual(cm.exception.phase, "validate")
                self.assertEqual(dut.steps, at)
                self.assertEqual(dut.up.valid.peek(), 0)
            with self.assertRaisesRegex(ValueError, "duplicate drive"):
                dut.poke({"up_payload": 1, "up.payload": 2})
            with self.assertRaises(ValueError):
                dut.poke("up_payload", -1)
            with self.assertRaises(ValueError):
                dut.step(0)
            dut.step(expect={"down_valid": 0})
        self.assertEqual(self.skid.replay_session("rejected.jsonl").cycle, 2)

    def test_await_timeout_preserves_session(self):
        with self.skid.sim() as dut:
            dut.reset(drive={"up_valid": 0, "up_payload": 0, "down_ready": 0})
            with self.assertRaises(WaitTimeout):
                dut.wait_until("down_valid", timeout=3)
            self.assertEqual(dut.cycle, 4)
            dut.up.valid.poke(1)
            self.assertEqual(dut.wait_until(lambda s: bool(s.down.valid.peek()), timeout=1), 1)

    def test_mismatch_is_terminal_and_replay_is_checked(self):
        record = self.cwd / "fail.jsonl"
        with self.assertRaises(Mismatch) as raised:
            with self.skid.sim(record=record) as dut:
                dut.reset()
                dut.buffered.head.expect(17)
        error = raised.exception
        self.assertTrue(error.terminal)
        self.assertEqual(error.expected, "00010001")
        self.assertEqual(error.actual, "00000000")
        self.assertEqual(error.path, "buffered.head")
        self.assertTrue(error.location["uri"].endswith("skid.syl"))
        self.assertEqual(self.skid.replay_session(record).failure["phase"], "expect")
        with self.assertRaises(FileExistsError):
            with self.skid.sim(record=record):
                self.fail("existing recording was opened")
        lines = record.read_text().splitlines()
        record.write_text("\n".join(lines[:-1]) + "\n")
        with self.assertRaisesRegex(ReplayError, "incomplete"):
            self.skid.replay_session(record)
        last = json.loads(lines[-2])
        last["reply"]["error"]["actual"] = "00010001"
        lines[-2] = json.dumps(last)
        record.write_text("\n".join(lines) + "\n")
        with self.assertRaisesRegex(ReplayError, "diverged"):
            self.skid.replay_session(record)

    def test_assertion_at_edge_before_commit(self):
        design = Design(FAULT, "BackpressureProbe", params={"INJECT": True}, cwd=self.cwd)
        with self.assertRaises(AssertionFailed) as raised:
            with design.sim(record="assertion.jsonl") as dut:
                dut.reset()
                dut.step(5, drive={"active": 1, "ready": 0})
        self.assertEqual(raised.exception.cycle, 2)
        self.assertEqual(raised.exception.attempted_cycle, 3)
        self.assertEqual(raised.exception.phase, "rising")
        self.assertEqual(raised.exception.path, "BackpressureProbe.assert[0]")
        self.assertEqual(design.replay_session("assertion.jsonl").failure["code"], "assertion")

    def test_dut_messages(self):
        with Design(FIXTURE, "Logger").sim() as dut:
            dut.step(2)
            self.assertEqual(dut.logs, ("[cycle 1] Logger: sampled", "[cycle 2] Logger: sampled"))
            self.assertFalse(dut.logs_truncated)
            dut.step(160)
            self.assertTrue(dut.logs_truncated)
            self.assertEqual(len(dut.logs), 128)

    def test_overlap_diagnostics_and_strict_mode(self):
        design = Design(FIXTURE, "Overlap", cwd=self.cwd)
        with design.sim(record="overlap.jsonl") as dut:
            dut.poke(i=1)
            self.assertEqual(dut.warnings[0]["code"], "W_SIM_UNIQUE")
            self.assertEqual(dut.warnings[0]["path"], "Overlap.y")
            self.assertFalse(dut.warnings_truncated)
            dut.poke(i=0)
            self.assertEqual(dut.warnings, ())
        self.assertEqual(design.replay_session("overlap.jsonl").requests, 2)
        with self.assertRaises(SimulationError) as raised:
            with design.sim(strict_unique=True) as dut:
                dut.poke(i=1)
        self.assertTrue(raised.exception.terminal)
        self.assertEqual(raised.exception.code, "runtime")

    def test_first_memory_probe_never_settles_even_with_fail_on_x(self):
        fifo = Design(
            ROOT / "examples/std/fifo.syl", "SyncFifo", params={"T_WIDTH": 8, "DEPTH": 4},
            cwd=ROOT,
        )
        path = self.cwd / "initial.jsonl"
        with fifo.sim(record=path, fail_on_x=True) as dut:
            for address in (-1, 2**32, True):
                with self.assertRaises(ValueError):
                    dut.memory("storage", address)
            for name, address, count in (
                ("missing", 0, 1), ("storage", 3, 2), ("storage", 2**32 - 1, 1)
            ):
                with self.assertRaises(SimulationError) as rejected:
                    dut.read_memory(name, address, count)
                self.assertFalse(rejected.exception.terminal)
                self.assertEqual((dut.steps, dut.cycle), (0, 0))
            self.assertEqual(dut.read_memory("storage", 0, 4), ["xxxxxxxx"] * 4)
            self.assertEqual((dut.steps, dut.cycle), (0, 0))
        header, first, end = map(json.loads, path.read_bytes().splitlines())
        self.assertTrue(header["ready"]["fail_on_x"])
        self.assertEqual(first["request"]["op"], "memory")
        self.assertEqual(first["reply"]["step"], 0)
        self.assertEqual(end, {"end": 1})
        replayed = fifo.replay_session(path, fail_on_x=True)
        self.assertEqual((replayed.requests, replayed.steps, replayed.cycle), (1, 0, 0))

    def test_read_fifo_memory_preserves_unknown_words_and_time(self):
        fifo = Design(
            ROOT / "examples/std/fifo.syl", "SyncFifo", params={"T_WIDTH": 8, "DEPTH": 4},
            cwd=ROOT,
        )
        recording = self.cwd / "fifo.jsonl"
        with fifo.sim(record=recording) as dut:
            self.assertEqual(dut.memory("storage", 0), "xxxxxxxx")
            self.assertEqual((dut.steps, dut.cycle), (0, 0))
            dut.reset()
            dut.step(drive={"push": 1, "wdata": 17, "pop": 0})
            at = (dut.steps, dut.cycle)
            self.assertEqual(dut.memory("SyncFifo.storage", 0), 17)
            self.assertEqual(dut.memory("std.fifo.SyncFifo.storage", 0), 17)
            with self.assertRaises(SimulationError):
                dut.memory("wrong.SyncFifo.storage", 0)
            words = dut.read_memory("storage", 0, 4)
            self.assertEqual(words, [17, "xxxxxxxx", "xxxxxxxx", "xxxxxxxx"])
            with self.assertRaises(UnknownValue):
                int(words[1])
            with self.assertRaises(SimulationError) as invalid:
                dut.read_memory("storage", 3, 2)
            self.assertFalse(invalid.exception.terminal)
            with self.assertRaises(ValueError):
                dut.memory("storage", -1)
            with self.assertRaises(ValueError):
                dut.read_memory("storage", 0, 257)
            self.assertEqual(at, (dut.steps, dut.cycle))
            dut.step(drive={"wdata": 34})
            self.assertEqual(dut.read_memory("storage", 0, 2), [17, 34])
        self.assertEqual(fifo.replay_session(recording).cycle, 3)

    def test_recording_matches_source_settings_and_memory_before_driving(self):
        source = self.cwd / "rom_test.syl"
        source.write_text(
            'cell Rom(clk: in Clock) -> q: UInt<8> {\n'
            '    @mem_init_file("boot.hex") mem words: [4] UInt<8>\n'
            '    q := mem_read_comb(words, 2)\n'
            '}\n'
        )
        (self.cwd / "boot.hex").write_text("@2 5a\n")
        (self.cwd / "other image.hex").write_text("@2 43\n")
        rom = Design(source.name, "Rom", cwd=self.cwd)
        with rom.sim(record="rom.jsonl") as dut:
            self.assertEqual(dut.memory("words", 2), 0x5A)
            self.assertEqual((dut.steps, dut.cycle), (0, 0))
            self.assertEqual(dut.q.peek(), 0x5A)
            self.assertEqual((dut.steps, dut.cycle), (1, 0))
        with rom.sim(mem_init={"Rom.words": "other image.hex"}) as overlaid:
            self.assertEqual(overlaid.memory("words", 2), 0x43)
            self.assertEqual((overlaid.steps, overlaid.cycle), (0, 0))
            overlaid.q.expect(0x43)
        alternate = Design(source.name, "Rom", cwd=self.cwd, resources={"boot.hex": "other image.hex"})
        with alternate.sim() as configured:
            configured.q.expect(0x43)
        self.assertEqual(rom.replay_session("rom.jsonl").requests, 2)
        with self.assertRaisesRegex(ReplayError, "selected design"):
            alternate.replay_session("rom.jsonl")
        with self.assertRaisesRegex(ReplayError, "selected design"):
            rom.replay_session("rom.jsonl", fail_on_x=True)
        # Same interface and identical expected value but different source.
        source.write_text(source.read_text().replace("mem_read_comb(words, 2)", "0x5A"))
        with self.assertRaisesRegex(ReplayError, "selected design"):
            rom.replay_session("rom.jsonl")

    def test_host_assertion_replays_only_accepted_requests(self):
        with self.assertRaisesRegex(AssertionError, "host check"):
            with self.skid.sim(record="host.jsonl") as dut:
                dut.reset()
                dut.buffered.head.expect(0)
                raise AssertionError("host check")
        report = self.skid.replay_session("host.jsonl")
        self.assertIsNone(report.failure)
        self.assertEqual(report.cycle, 1)

    def test_recording_paths_follow_design_cwd_or_explicit_absolute_path(self):
        checkout = self.cwd / "design"
        checkout.mkdir()
        design = Design(SKID, "CheckedSkid", cwd=checkout)
        with self.assertRaises(FileNotFoundError):
            with design.sim(record="missing/run.jsonl"):
                self.fail("missing recording directory was created")
        for path in ("relative.jsonl", self.cwd / "artifacts" / "external.jsonl"):
            if isinstance(path, Path):
                path.parent.mkdir()
            with design.sim(record=path) as dut:
                dut.reset()
            self.assertTrue((checkout / path).is_file())
            self.assertEqual(design.replay_session(path).cycle, 1)

    def test_saved_instance_and_startup_diagnostics(self):
        cmd = [os.environ.get("SYLC", "sylc"), "instance", str(FIXTURE), "--top", "Sample"]
        subprocess.run(cmd + ["--param", "W=77", "--out", "saved.json"], cwd=self.cwd, check=True)
        with Design(FIXTURE, instance="saved.json", cwd=self.cwd).sim() as dut:
            self.assertEqual(dut.ports["q"].width, 77)
        with self.assertRaises(SylcError) as raised:
            with Design(FIXTURE, "NoSuchCell").sim():
                self.fail("invalid top was accepted")
        self.assertIn("NoSuchCell", raised.exception.diagnostics)
