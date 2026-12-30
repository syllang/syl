"""Run with python3 cpu-lab/native-sim/tests/test_measure.py."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import measure
from measure_stats import bootstrap, contrasts, interaction, label, paired


class PairedTests(unittest.TestCase):
    def test_pair_ratios_and_order(self):
        rows = []
        for i in range(7):
            times = {"v": {"hot_ns": 22 + 2*i}, "s": {"hot_ns": 11 + i}}
            rows.append(dict(reversed(times.items())) if i % 2 else times)
        result = paired(rows, "v", "s")
        self.assertEqual(result["ratios"], [2] * 7)
        self.assertEqual(result["ci95"], [2, 2])
        self.assertEqual(result["above"], [1])
        self.assertTrue(result["noisy"])
        with self.assertRaises(ValueError):
            paired(rows[:6], "v", "s")
        rows[1] = rows[0]
        with self.assertRaises(ValueError):
            paired(rows, "v", "s")

    def test_threshold(self):
        rows = []
        for i in range(7):
            row = {"v": {"hot_ns": 500 + i - 3}, "s": {"hot_ns": 100}}
            rows.append(dict(reversed(row.items())) if i % 2 else row)
        result = paired(rows, "v", "s")
        self.assertFalse(result["noisy"])
        self.assertEqual(result["crossing"], [5])
        self.assertEqual(bootstrap(result["ratios"]), result["ci95"])

    def test_factorial(self):
        groups = contrasts(["T02", "T04"], {"T02", "T04"})
        self.assertEqual(groups["drop-T02"], ["jit-T04", "jit-T02+T04"])
        group = groups["T02*T04"]
        row = dict(zip(group, ({"hot_ns": x} for x in [40, 50, 100, 10])))
        reverse = dict(reversed(row.items()))
        self.assertEqual(interaction([row, reverse]*4, group)["ci95"], [2, 2])

    def test_matrix(self):
        names = ["T01", "T02", "T03", "T04", "T06", "T07", "T09"]
        variants = measure.configs(names)
        self.assertEqual(variants[label(names)]["opt"],
                         ["bits", "dedup", "lazy", "sparse", "writeback"])
        self.assertNotIn("jit-T03", variants)
        self.assertIn("jit-T02+T03", variants)
        self.assertIn("jit-T06+T07", variants)
        with self.assertRaises(ValueError):
            measure.configs(["T03"])


class ScheduleTests(unittest.TestCase):
    def test_schedule_pairs(self):
        names = ["T01", "T02", "T03", "T04", "T09"]
        variants = measure.configs(names, schedules=["reuse", "pending"])
        self.assertEqual(variants["jit-T01+reuse"]["opt"], ["reuse"])
        self.assertEqual(variants["jit-T01+T02+pending"]["opt"], ["pending", "sparse"])
        self.assertEqual(measure.request_plan(variants["jit-T01+T02"]), "sparse-shared")
        self.assertEqual(measure.request_plan(variants["jit-T01+T02+pending"]), "pending")
        self.assertNotIn("jit-T01+T02+reuse", variants)
        groups = measure.schedule_contrasts(names, {"T01", "T04", "T09", "reuse"},
                                            ["reuse", "pending"])
        self.assertEqual(groups["pending-conditional"], ["jit-T01+T02", "jit-T01+T02+pending"])
        self.assertEqual(groups["drop-reuse"], ["jit-T01+T04+T09", "jit-T01+T04+T09+reuse"])
        for invalid in [{"reuse"}, {"pending", "T01"}, {"T01", "T02", "reuse", "pending"}]:
            with self.assertRaises(ValueError):
                measure.config_for(invalid)

    def test_reuse_counts(self):
        config = measure.configs([], "reuse")["jit-reuse"]
        summary = dict(cycles=50, request_plan="reuse", reuse_hits=49, reuse_fallbacks=1,
                       pending_counts=[0]*6)
        measure.validate_plan(summary, config, False)
        for change in [dict(request_plan="static"), dict(reuse_hits=50), dict(reuse_hits=-1)]:
            with self.assertRaises(ValueError):
                measure.validate_plan({**summary, **change}, config, False)

    def test_pending_profile(self):
        config = measure.configs([], "pending")["jit-pending"]
        summary = dict(cycles=50, request_plan="pending", reuse_hits=0, reuse_fallbacks=0,
                       pending_counts=[10, 5, 1, 200, 250, 100])
        measure.validate_plan(summary, config, True)
        with self.assertRaises(ValueError):
            measure.validate_plan(summary, config, False)
        for counters in [[0]*6, [10, 20, 1, 1, 1, 0], [10, 5, 1, 1, 2, 2]]:
            with self.assertRaises(ValueError):
                measure.validate_plan(dict(summary, pending_counts=counters), config, True)


class EvidenceTests(unittest.TestCase):
    def evidence(self, **changes):
        base = dict(engine="cpu-jit", cache=True, cycles=104366159, retired=18658585,
                    traps=5412, first_ns=10, hot_ns=1000, bus=100, writes=10, pc=0x80000144,
                    shutdown=0x5555, finished=True, init="zero", assertions=True, threads=1,
                    compare=1, checksum=0, raw_start=0, raw_end=0, fallback=None, restart=False,
                    opt=[], jit_ns=100, frontend_ns=20, compile_ns=120, phase="full",
                    device="byte", profile=None, mode="hot", jit_edges=104366159, code_bytes=100)
        base.update(changes)
        return measure.validate(base, "cpu-jit", "true", "hot", False, False,
                                measure.configs([])["jit-base"], 1200)

    def test_gate(self):
        self.assertEqual(self.evidence()["shutdown"], 0x5555)
        for key, value in dict(engine="cpu-ref", cache=1, cycles=104366158, traps=5411,
                               threads=2, assertions=False, shutdown=0, first_ns=1001,
                               hot_ns=1100, finished=False, fallback="cpu-ref", restart=True,
                               phase="requests", code_bytes=0, profile={"drive_ns": 1},
                               jit_edges=0, opt=["sparse"], checksum=-1).items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.evidence(**{key: value})


if __name__ == "__main__":
    unittest.main()
