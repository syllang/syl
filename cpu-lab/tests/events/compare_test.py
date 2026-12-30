"""Exercise mutations through the same file format and CLI as real observations."""

import json
from pathlib import Path
from subprocess import run
import sys
from tempfile import TemporaryDirectory
import unittest

LAB = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(LAB))
import events

HEADER = events.header(design="dual", image="repeat", seed=7, model="external",
                       config={"slots": 2}, tool="python")
STORE = dict(byte_addr=16, mask=3, data=0xFE12, logical_store_id="st/0")
BUS = events.bus(0, **STORE)


def item(n, **changes):
    # Two slots wrap at order 2. Two generations execute the same PC.
    values = dict(hart=0, order=n, token=f"rob/{n % 2}/{n // 2}", pc=4 * (n % 2),
                  insn=0x00108093, next_pc=4, gpr=[1, n + 1])
    values.update(changes)
    return events.commit(**values)


def scenario():
    return [
        events.frame(0, inputs={"irq": 0}, debug=[
            events.debug(0, "rob/0/0", "accept"), events.debug(1, "rob/1/0", "accept"),
            events.debug(2, "wrong", "accept", parent="rob/0/0"),
        ]),
        events.frame(1, debug=[
            events.debug(0, "rob/0/0", "execute"),
            events.debug(1, "rob/1/0", "memory", transaction="st/0"),
            events.debug(2, "wrong", "cancel", reason="recovery"),
        ]),
        events.frame(2, arch=[item(0), item(1, store=STORE, gpr=None, next_pc=0)]),
        events.frame(3, arch=[item(2)]),
        events.frame(4, inputs={"ready": 0}, wait="fabric"),
        events.frame(5, bus=[BUS], arch=[item(3, gpr=None, trap={"cause": 3}, csr=[[0x341, 4]])]),
        events.frame(6, state={"halted": 1}),
    ]


def reference():
    rows = [events.frame(i, arch=[dict(a, token=f"ref/{i}")])
            for i, a in enumerate(a for r in scenario() for a in r["arch"])]
    rows[1]["arch"][0]["store"] = dict(STORE, logical_store_id="independent")
    return rows


class Compare(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.ref = self.root / "ref"
        self.actual = self.root / "actual"
        self.prefix = self.root / "prefix"
        self.expected = reference()
        self.rows = scenario()

    def write(self):
        events.write(self.ref, HEADER, self.expected)
        events.write(self.actual, HEADER, self.rows)

    def cli(self, *args, status):
        process = run([sys.executable, "-IB", LAB / "events", *args],
                      text=True, capture_output=True)
        self.assertEqual(status, process.returncode, process.stderr + process.stdout)
        return json.loads(process.stdout)

    def failure(self, code, cycle, *args, write=True):
        if write:
            self.write()
        result = self.cli("compare", self.ref, self.actual, "--prefix", self.prefix,
                          "--require-bus", *args, status=1)
        self.assertEqual(result["code"], code, result)
        self.assertEqual(result["actual"]["cycle"], cycle)
        replay = self.cli("replay", self.prefix, status=0)
        self.assertTrue(replay["ok"])
        self.assertEqual(replay["observed"], result)
        for side, source in [("actual", self.actual), ("reference", self.ref)]:
            saved = (self.prefix / f"{side}.jsonl").read_bytes()
            lines = source.read_bytes().splitlines(keepends=True)
            self.assertEqual(saved, b"".join(lines[:result[side]["lines"]]))
        return result

    def test_dual_repeat_wrap_delayed_store_external_wait(self):
        self.write()
        self.assertEqual(events.compare(self.ref, self.actual, first=2, idle=1, external=1,
                                        require_bus=True), dict(code="MATCH", ok=True, matched=4))

    def test_flip_minimal_and_first_error(self):
        self.rows[2]["arch"][0]["gpr"][1] ^= 1
        self.rows[2]["arch"][1]["order"] = 90
        result = self.failure("DIFF", 2)
        self.assertEqual(result["field"], "gpr")
        self.assertEqual(result["actual"]["lines"], 4)
        self.assertEqual(result["reference"]["lines"], 2)
        path = self.prefix / "actual.jsonl"
        path.write_bytes(b"".join(path.read_bytes().splitlines(keepends=True)[:-1]))
        self.assertFalse(events.replay(self.prefix)["ok"])

    def test_skip(self):
        self.rows[2]["arch"].pop()
        self.failure("ORDER", 3)

    def test_duplicate_logical(self):
        self.rows[3]["arch"][0]["store"] = STORE
        self.failure("DUP_STORE", 3)

    def test_duplicate_physical(self):
        self.rows[5]["bus"].append(BUS)
        self.failure("DUP_BUS", 5)

    def test_swap(self):
        self.rows[2]["arch"].reverse()
        self.failure("ORDER", 2)

    def test_end_early_actual(self):
        self.rows = self.rows[:2]
        self.rows[1]["debug"].extend(events.debug(i, f"rob/{i}/0", "cancel") for i in range(2))
        self.failure("MISSING", 2)

    def test_end_early_reference(self):
        self.expected.pop()
        self.failure("EXTRA", 5)

    def test_first_timeout(self):
        self.failure("FIRST_TIMEOUT", 1, "--first", "1")

    def test_idle_timeout(self):
        self.failure("IDLE_TIMEOUT", 6, "--idle", "0")

    def test_external_timeout(self):
        self.failure("EXTERNAL_TIMEOUT", 4, "--external", "0")

    def test_cancelled(self):
        self.rows[3]["arch"][0]["token"] = "wrong"
        self.failure("CANCELLED", 3)

    def test_token_generation(self):
        self.rows[3]["arch"][0]["token"] = "rob/0/0"
        self.failure("REUSE", 3)

    def test_commit_link(self):
        self.rows[2]["debug"] = [events.debug(0, "rob/1/0", "commit")]
        self.failure("LINK", 2)

    def test_trap_write(self):
        self.rows[5]["arch"][0]["gpr"] = [2, 7]
        self.failure("TRAP", 5)

    def test_unknown(self):
        with self.assertRaises(ValueError):
            events.fire("x", 1)
        self.rows[2]["arch"][0]["gpr"][1] = "z"
        self.failure("RETIRE", 2)

    def test_store_corrupt(self):
        self.rows[5]["bus"] = [dict(BUS, mask=1)]
        self.failure("BUS_DATA", 5)

    def test_undrained(self):
        self.rows[5]["bus"] = []
        self.failure("BUS_TAIL", 7)

    def test_truncated(self):
        self.write()
        self.ref.write_bytes(b"".join(self.ref.read_bytes().splitlines(keepends=True)[:-1]))
        self.failure("TRUNCATED", 7, write=False)

    def test_trailing(self):
        self.write()
        with self.actual.open("a") as stream:
            stream.write("{}\n")
        self.failure("TRAILING", 7, write=False)

    def test_version(self):
        events.write(self.ref, HEADER, self.expected)
        events.write(self.actual, dict(HEADER, schema="v2"), self.rows)
        self.failure("VERSION", 0, write=False)

    def test_input_identity(self):
        events.write(self.ref, HEADER, self.expected)
        events.write(self.actual, dict(HEADER, seed=8), self.rows)
        self.failure("INPUT", 0, write=False)

    def test_live_tail(self):
        self.rows[-1]["debug"] = [events.debug(0, "leak", "accept")]
        self.failure("LIVE_TAIL", 7)

    def test_incomplete(self):
        events.write(self.ref, HEADER, self.expected)
        events.write(self.actual, HEADER, self.rows, drained=False)
        self.failure("INCOMPLETE", 7, write=False)

    def test_wrong_reference(self):
        self.expected[0]["arch"][0]["insn"] = "x"
        self.assertEqual(self.failure("RETIRE", 2)["side"], "reference")

    def test_early_store(self):
        self.rows[0]["bus"] = [BUS]
        self.failure("EARLY_BUS", 0)

    def test_multiple_harts(self):
        other = item(0, hart=1, token="other")
        self.expected.insert(0, events.frame(0, arch=[other]))
        for cycle, row in enumerate(self.expected):
            row["cycle"] = cycle
        self.rows[5]["arch"].append(other)
        self.write()
        self.assertEqual(events.compare(self.ref, self.actual)["matched"], 5)


if __name__ == "__main__":
    unittest.main()
