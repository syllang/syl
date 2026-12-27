#!/usr/bin/env python3
"""Optional sweep of every opcode/funct3/funct7 combination.

Sample five register-field patterns, including exact ECALL and EBREAK words.
Each case starts with zero registers and accepts one instruction. The main
differential suite covers programs, faults, stalls and nonzero operands.
"""

from collections import Counter
from itertools import product
from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True
from driver_test import Simulation, describe
from isa_test import Access, Machine, Retire
from rv32_differential_test import build


REGISTERS = ((0, 0, 0), (0, 1, 0), (1, 1, 1), (31, 31, 31), (7, 12, 15))
WORD = 0xA5015AFE  # Distinct bytes, including signed values.


def execute(dut: Simulation, insn: int) -> Retire:
    p = dut.p
    p.rst, p.i_ready, p.d_ready, p.d_rdata = 1, 0, 1, WORD
    dut.evaluate(0, record=False)
    dut.evaluate(1, record=False)
    p.rst, p.i_ready, p.i_rdata = 0, 1, insn
    dut.evaluate(0, record=False)
    if not p.i_valid or p.i_addr:
        raise AssertionError(f"bad reset fetch before {insn:#010x}")
    dut.evaluate(1, record=False)
    p.i_ready = 0
    access = None
    for _ in range(40):  # Include the 32 iterative multiply/divide steps.
        dut.evaluate(0, record=False)
        if p.d_valid:
            if access or p.d_fault or p.retire_valid:
                raise AssertionError(f"unexpected memory effect for {insn:#010x}")
            access = Access(p.d_addr, p.d_wstrb, p.d_wdata, 0 if p.d_wstrb else WORD)
        if p.retire_valid:
            event = Retire(p.retire_pc, p.retire_insn, p.retire_rd, p.retire_data,
                           p.retire_cause if p.retire_trap else None, access)
            dut.evaluate(1, record=False)
            if bool(p.halted) != (event.trap is not None):
                raise AssertionError(f"wrong halt status for {insn:#010x}")
            return event
        dut.evaluate(1, record=False)
    raise AssertionError(f"retirement timeout for {insn:#010x}")


def main() -> None:
    target = Path(__file__).resolve().parents[2] / "target"
    target.mkdir(exist_ok=True)
    counts: Counter[int | None] = Counter()
    with tempfile.TemporaryDirectory(dir=target) as work:
        dut = Simulation(build(Path(work), False), vcd=None)
        try:
            fields = product(range(128), range(8), range(128), REGISTERS)
            for f7, f3, op, (rs1, rs2, rd) in fields:
                word = f7 << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
                ref = Machine(lambda pc, insn=word: insn, lambda addr, mask, data: 0 if mask else WORD)
                expected = ref.step()
                actual = execute(dut, word)
                if actual != expected:
                    raise AssertionError(f"expected {describe(expected)}\nobserved {describe(actual)}")
                counts[actual.trap] += 1
        finally:
            dut.close()
    if sum(counts.values()) != 128 * 8 * 128 * len(REGISTERS) or not counts[2] or not counts[None]:
        raise AssertionError(f"incomplete sweep {counts}")
    print(f"PASS RV32IM {sum(counts.values())} raw instructions including {counts[2]} illegal words")


if __name__ == "__main__":
    main()
