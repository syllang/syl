"""Run with python3 -IB cpu-lab/tests/oracle/oracle_test.py."""

import argparse
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
sys.path[:0] = [os.environ.get("CPU_LAB", str(LAB)), str(HERE.parent), str(LAB.parent / "tests/rv32")]
from oracle import Bus, Cfu, Dma, Machine, Monitor, Mul, Violation, frames

RV = [0x00300093, 0x00400113, 0x022081b3, 0x00118233]
LA = [0x02800c01, 0x02801002, 0x001c0823, 0x00100464]


class Architectural(unittest.TestCase):
    def test_public(self):
        for isa, image in [("rv32", RV), ("la32r", LA)]:
            cpu = Machine(isa, image)
            for i, value in enumerate((3, 4, 12, 15)):
                self.assertEqual(cpu.step(), dict(pc=4*i, next_pc=4*i+4, insn=image[i],
                                                  gpr=[i+1, value], store=None, trap=None,
                                                  kind="retire"))
            with self.assertRaises(StopIteration):
                cpu.step()

    def test_traps(self):
        for isa, illegal in [("rv32", 0x0b), ("la32r", 0xfc000000)]:
            row = Machine(isa, [illegal]).step()
            self.assertEqual((row["gpr"], row["store"], row["trap"]), (None, None, "illegal"))
        for w, kind in [(0x2013 | 0x100000 | 0x70, "illegal"),
                        (0x00102023 | 0x100, "store-misaligned"),
                        (0x00102003, "load-misaligned"), (0x002000ef, "instruction-misaligned")]:
            row = Machine("rv32", [w]).step()
            self.assertEqual((row["gpr"], row["store"], row["trap"]), (None, None, kind))

    def test_extensions(self):
        for isa, image in [
            ("rv32", [0x0020818b, 0x0020918b, 0x0020a18b, 0x0220a18b, 0x0020a18b]),
            ("la32r", [0xfc000823, 0xfc008823, 0xfc010823, 0xfc018823, 0xfc010823]),
        ]:
            cpu = Machine(isa, image, regs={1:0xff00ffff, 2:0x01010101}, fx=True)
            self.assertEqual([cpu.step()["gpr"][1] for _ in image],
                             [0x00010000, 254, 0x20101, 0x20101, 0x20102])
            self.assertEqual(cpu.counts, [2, 1])

    def test_zero_wrap_and_truncation(self):
        for isa, first, second in [("rv32", 0x00300013, 0x022081b3),
                                    ("la32r", 0x02800c00, 0x001c0823)]:
            cpu = Machine(isa, [first, second], pc=0xfffffffc, regs={1:-1, 2:3})
            self.assertIsNone(cpu.step()["gpr"])
            self.assertEqual(cpu.pc, 0)
            self.assertEqual(cpu.step()["gpr"], [3, 0xfffffffd])

    def test_branch(self):
        # A backwards branch followed by a fall-through at zero.
        for isa, words in [("rv32", [0xfff08093, 0xfe009ee3]),
                           ("la32r", [0x02bffc21, 0x5ffffc20])]:
            cpu = Machine(isa, words, regs={1:2})
            self.assertEqual([cpu.step()["next_pc"] for _ in range(4)], [4, 0, 4, 8])

    def test_byte_effects(self):
        for isa, words in [("rv32", [0x001000a3, 0x00100103, 0x00104183]),
                           ("la32r", [0x29000401, 0x28000402, 0x2a000403])]:
            cpu = Machine(isa, words, regs={1:0x557788ff})
            self.assertEqual(cpu.step()["store"], [1,1,255])
            self.assertEqual(cpu.step()["gpr"], [2, 0xffffffff])
            self.assertEqual(cpu.step()["gpr"], [3, 255])
            self.assertEqual(cpu.memory, {1:255})


class Contracts(unittest.TestCase):
    def reject(self, code, fn, *args, **kw):
        with self.assertRaises(Violation) as error:
            fn(*args, **kw)
        self.assertEqual(error.exception.code, code)

    def test_bus(self):
        bus = Bus({0:12})
        bus.request(0, 1, 0)
        bus.request(1, 1, 0, 5, 0xffffffff)
        bus.request(0, 2, 0)
        self.reject("duplicate-request", bus.request, 0, 1, 0)
        self.reject("read-data", bus.response, 0, 2, 12)
        bus.response(0, 2, 0x00ff00ff)
        bus.response(1, 1)
        self.reject("bus-tail", bus.finish)
        bus.response(0, 1, 12)
        self.reject("orphan-response", bus.response, 0, 1, 12)
        bus.finish()

    def test_dma(self):
        d = Dma({0:5,4:6}, latency=3)
        d.start(0, 0, 0, 16, 1)
        d.start(1, 1, 4, 20, 1)
        d.request(1, 0, 0, 0)
        d.request(2, 1, 0, 4)
        self.reject("unexpected-response", d.response, 3, 0, 5)
        d.response(5, 1, 6)
        d.response(6, 0, 5)
        self.reject("write-data", d.request, 7, 1, 1, 20, 5)
        d.request(7, 1, 1, 20, 6)
        d.request(8, 0, 1, 16, 5)
        self.reject("unexpected-done", d.done, 8, 0)
        d.response(9, 0)
        d.done(9, 0)
        d.response(10, 1)
        d.done(11, 1)
        d.start(12, 1, 0, 0, 0)
        self.reject("dma-tail", d.finish)
        d.done(12, 1)
        d.finish()
        self.assertEqual([d.bus.memory[a] for a in (16, 20)], [5,6])

    def test_monitor(self):
        m = Monitor(3, source=True)
        e = m.observe
        self.reject("source", e, 0, "accept", "a")
        e(0, "accept", "a", slot=0, wake=True, write=True, source="op:1")
        e(0, "accept", "b", slot=1, deps=["a"], source="op:2")
        e(1, "issue", "a", mul=True, lhs=3, rhs=4)
        self.reject("early-issue", e, 2, "issue", "b")
        self.reject("early-completion", e, 3, "complete", "a", data=12)
        self.reject("product", e, 4, "complete", "a", data=13)
        e(4, "complete", "a", data=12)
        self.reject("missing-wake", e, 4, "commit", "a")
        e(4, "wake", "a")
        e(4, "issue", "b")
        e(4, "complete", "b")
        self.reject("wrong-write", e, 4, "write", "a", data=11)
        e(4, "write", "a", data=12)
        self.reject("write-conflict", e, 4, "write", "b")
        self.reject("out-of-order", e, 5, "commit", "b")
        e(5, "commit", "a")
        self.reject("micro-tail", m.finish)
        e(5, "commit", "b")
        m.finish()

    def test_kill(self):
        m = Monitor()
        e = m.observe
        e(0, "accept", "a", slot=2)
        e(0, "issue", "a", mul=True)
        e(1, "kill", "a", drain=True)
        e(1, "accept", "b", slot=2)
        self.reject("stale-token", e, 1, "complete", "a", slot=2)
        e(1, "drain", "a")
        self.reject("orphan-drain", e, 2, "drain", "a")
        e(2, "kill", "b")
        m.finish()

    def test_mul(self):
        for latency in (1, 3, 6):
            m = Mul(latency)
            m.sample(req_valid=1, req_ready=1, req_token=3, req_lhs=7, req_rhs=8,
                     rsp_valid=0, rsp_ready=1)
            for _ in range(latency-1):
                m.sample(req_valid=0, req_ready=0, stall=1, rsp_valid=0, rsp_ready=1)
                m.sample(req_valid=0, req_ready=1, rsp_valid=0, rsp_ready=1)
            for ready in (0, 1):
                m.sample(req_valid=0, req_ready=0, rsp_valid=1, rsp_ready=ready,
                         rsp_token=3, rsp_value=56)
            m.finish()
        self.reject("unknown-or-range", m.sample,
                    req_valid="x", req_ready=1, rsp_valid=0, rsp_ready=1)

    def test_cfu(self):
        a, b = Cfu(), Cfu()
        idle = dict(valid=0, ready=0, cmd_valid=0, cmd_ready=0,
                    out_valid=0, out_ready=1, drained=0, count=0)
        for unit in (a, b):
            unit.sample(**dict(idle, valid=1, ready=1, tag=1, lhs=9, rhs=3))
        cmd = dict(idle, cmd_valid=1, cmd_lhs=9, cmd_rhs=3, cmd_tag=1, permit=1)
        self.reject("cfu-admission", a.sample,
                    **dict(cmd, valid=1, ready=1, tag=2, lhs=5, rhs=6, cmd_ready=1,
                           respond=1, out_valid=1, out_tag=1, result=13))
        a.sample(**cmd)
        b.sample(**dict(cmd, cmd_ready=1, respond=1, out_valid=1, out_tag=1, result=13))
        a.sample(**dict(cmd, cmd_ready=1, kill=1))
        a.sample(**dict(idle, count=1, local_reset=1))
        a.sample(**dict(idle, count=1, drained=1, respond=1))
        self.reject("cfu-admission", a.sample, **idle)
        a.sample(**dict(idle, ready=1))
        b.sample(**dict(idle, ready=1, count=1))
        self.reject("count", b.sample, **dict(idle, ready=1))
        a.finish()
        b.finish()


class CrossChecks(unittest.TestCase):
    def test_events(self):
        import events

        image = [0x00100093, 0x00102023, 0x00100073]
        header = events.header(design="Q", image="store", seed=0, model="rv32", config={}, tool="python")
        with tempfile.TemporaryDirectory() as work:
            ref, dut, mutant = (Path(work) / name for name in ("ref", "dut", "mutant"))
            events.write(ref, header, frames(Machine("rv32", image), 3))
            observed = [
                events.frame(0, arch=[events.commit(0, 0, "a", 0, image[0], 4, gpr=[1,1]),
                                      events.commit(0, 1, "b", 4, image[1], 8,
                                                    store=dict(byte_addr=0, mask=15, data=1,
                                                               logical_store_id="s"))]),
                events.frame(1, arch=[events.commit(0, 2, "c", 8, image[2], 8,
                                                    trap={"cause":"breakpoint"})]),
                events.frame(2, bus=[events.bus(0, "s", 0, 15, 1)])]
            events.write(dut, header, observed)
            result = events.compare(ref, dut, require_bus=True)
            self.assertTrue(result["ok"], result)
            observed[0]["arch"][0]["gpr"][1] ^= 1
            events.write(mutant, header, observed)
            self.assertFalse(events.compare(ref, mutant, require_bus=True)["ok"])

    def test_baseline_rv32(self):
        from programs_test import random_program
        from isa_test import Machine as Baseline
        from memory_test import Memory

        total = 0
        with tempfile.TemporaryDirectory() as tmp:
            for seed in (0x53594c, 0x12345678, 0xdeadbeef):
                binary = random_program(seed, 1000).assemble(Path(tmp))
                memory = Memory(binary)
                other = Baseline(memory.fetch, memory.transfer)
                cpu = Machine("rv32", [w for w, in struct.iter_unpack("<I", binary)])
                while not other.halted:
                    ref = other.step()
                    step = cpu.step()
                    total += 1
                    self.assertEqual(step["pc"], ref.pc)
                    self.assertEqual(step["insn"], ref.insn)
                    self.assertEqual(step["gpr"], [ref.rd, ref.data] if ref.rd else None)
                    self.assertEqual(step["trap"], "breakpoint" if ref.trap == 3 else None)
                    self.assertEqual(cpu.regs, other.reg)
                    self.assertEqual(cpu.pc, other.pc)
                self.assertEqual(bytes(cpu.memory.get(0x1000+i, 0) for i in range(4096)), memory.ram)
        print(f"RV32IM cross-checked {total} steps")

    def test_llvm_la(self):
        src = """addi.w $r1,$r0,3
addi.w $r2,$r0,4
mul.w $r3,$r1,$r2
add.w $r4,$r3,$r1
sub.w $r5,$r2,$r4
srai.w $r6,$r5,2
st.h $r6,$r0,2
ld.hu $r7,$r0,2
bl 8
addi.w $r7,$r0,0
break 0
"""
        result = subprocess.run(["llvm-mc", "-triple=loongarch32", "-show-encoding"],
                                input=src, capture_output=True, check=True, text=True)
        words = [int.from_bytes(bytes(int(b, 16) for b in line.split(",")), "little")
                 for line in re.findall(r"encoding: \[([^\]]+)\]", result.stdout)]
        self.assertEqual(words[:4], LA)
        cpu = Machine("la32r", words)
        self.assertEqual([cpu.step()["trap"] for _ in range(10)], [None]*9 + ["breakpoint"])
        self.assertEqual(cpu.regs[1:8], [36, 4, 12, 15, 0xfffffff5, 0xfffffffd, 65533])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cross-check", action="store_true")
    classes = [Architectural, Contracts]
    if parser.parse_args().cross_check:
        classes.append(CrossChecks)
    suite = unittest.TestSuite(unittest.defaultTestLoader.loadTestsFromTestCase(c) for c in classes)
    sys.exit(not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful())
