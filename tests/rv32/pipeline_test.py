#!/usr/bin/env python3
"""Check exact RV32Core stage timing in Syl's four-state reference simulator."""

import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
UNKNOWN = "x" * 32
EBREAK = 0x00100073
ADDI_X1_6 = 0x00600093


class Trace:
    """Each cycle samples the buses and WB immediately before the edge."""

    def __init__(self):
        self.steps = []

    def reset(self):
        self.steps.append({
            "drive": {"rst": 1, "i_ready": 0, "i_rdata": UNKNOWN, "i_fault": "x",
                      "d_ready": 0, "d_rdata": UNKNOWN, "d_fault": "x"},
            "clocks": ["clk"],
            "expect": {"i_valid": 0, "d_valid": 0, "retire_valid": 0, "halted": 0},
        })

    def cycle(self, fetch=None, *, data=None, wb=None, cause=None, halted=False):
        # A None response stalls the addressed port. Unused data and fault
        # inputs are unknown so sampling off-handshake is a visible failure.
        drive = {"rst": 0, "i_ready": 0, "i_rdata": UNKNOWN, "i_fault": "x",
                 "d_ready": 0, "d_rdata": UNKNOWN, "d_fault": "x"}
        expect = {"i_valid": int(fetch is not None), "d_valid": int(data is not None),
                  "d_wstrb": 0, "d_wdata": 0, "retire_valid": int(wb is not None),
                  "retire_rd": 0, "retire_data": 0, "retire_trap": int(cause is not None),
                  "retire_cause": cause or 0, "halted": int(halted)}
        if fetch:
            address, response = fetch
            expect["i_addr"] = address
            if response is not None:
                fault = response == "fault"
                drive.update(i_ready=1, i_fault=int(fault), i_rdata=UNKNOWN if fault else response)
        if data:
            address, strobes, value, response = data
            expect.update(d_addr=address, d_wstrb=strobes, d_wdata=value)
            if response is not None:
                fault = response == "fault"
                drive.update(d_ready=1, d_fault=int(fault),
                             d_rdata=UNKNOWN if fault or strobes else response)
        if wb:
            pc, insn, rd, value = wb
            expect.update(retire_pc=pc, retire_insn=insn, retire_rd=rd, retire_data=value)
        self.steps.append({"drive": drive, "expect": expect})
        self.steps.append({"clocks": ["clk"]})


def arithmetic(t):
    # Consecutive ALU results to x1 compete for the x2 bypass. A dependent
    # ADD after LW inserts one bubble, then MEM waits two more cycles.
    t.reset()
    t.cycle((0, ADDI_X1_6))
    t.cycle((4, 0x00108093))  # addi x1, x1, 1
    t.cycle((8, 0x00108133))  # add x2, x1, x1
    t.cycle((12, 0x00002183))  # lw x3, 0(x0)
    t.cycle((16, 0x00310233), wb=(0, ADDI_X1_6, 1, 6))  # add x4, x2, x3
    t.cycle(wb=(4, 0x00108093, 1, 7))
    t.cycle(data=(0, 0, 0, None), wb=(8, 0x00108133, 2, 14))
    t.cycle(data=(0, 0, 0, None))
    t.cycle((20, 0x024182B3), data=(0, 0, 0, 0xFFFFFFFE))  # mul x5, x3, x4
    t.cycle((24, 0x00502223), wb=(12, 0x00002183, 3, 0xFFFFFFFE))  # sw x5, 4(x0)
    t.cycle()  # MUL loads operands
    t.cycle(wb=(16, 0x00310233, 4, 12))
    for _ in range(31):
        t.cycle()
    t.cycle((28, EBREAK))  # MUL leaves EX after 32 iterations
    t.cycle((32, 0x00502423))  # wrong-path store
    t.cycle(data=(4, 15, 0xFFFFFFE8, None), wb=(20, 0x024182B3, 5, 0xFFFFFFE8))
    t.cycle(data=(4, 15, 0xFFFFFFE8, 0))
    t.cycle(wb=(24, 0x00502223, 0, 0))
    t.cycle(wb=(28, EBREAK, 0, 0), cause=3)
    t.cycle(halted=True)


def redirects(t):
    # The previous run wrote x1. Reset hides stale RAM before BEQ reads it.
    # Keep an old-path fetch stalled through the redirect, then fault it.
    t.reset()
    t.cycle((0, 0x00008663))  # beq x1, x0, +12
    for _ in range(3):
        t.cycle((4, None))
    t.cycle((4, "fault"), wb=(0, 0x00008663, 0, 0))
    # The older load fault must squash both a taken branch and a store.
    t.cycle((12, 0x00002183))
    t.cycle((16, 0x00000463))  # beq x0, x0, +8
    t.cycle((20, 0x00302223))  # sw x3, 4(x0)
    t.cycle(data=(0, 0, 0, "fault"))
    t.cycle(wb=(12, 0x00002183, 0, 0), cause=5)
    t.cycle(halted=True)


def stalls(t):
    # The ADD must retain both WB operands across a stall in the older SW.
    t.reset()
    t.cycle((0, ADDI_X1_6))
    t.cycle((4, 0x00102023))  # sw x1, 0(x0)
    t.cycle((8, 0x00108133))
    t.cycle((12, EBREAK))
    t.cycle(data=(0, 15, 6, None), wb=(0, ADDI_X1_6, 1, 6))
    t.cycle(data=(0, 15, 6, None))
    t.cycle((16, None), data=(0, 15, 6, 0))
    t.cycle((16, None), wb=(4, 0x00102023, 0, 0))
    t.cycle((16, None), wb=(8, 0x00108133, 2, 12))
    t.cycle((16, None), wb=(12, EBREAK, 0, 0), cause=3)
    t.cycle((16, "fault"), halted=True)
    t.cycle(halted=True)

    # Cancel outstanding work on both ports and restart at the reset PC.
    t.reset()
    t.cycle((0, 0x00002223))  # sw x0, 4(x0)
    t.cycle((4, None))
    t.cycle((4, None))
    t.cycle((4, None), data=(4, 15, 0, None))
    t.reset()
    t.cycle((0, "fault"))
    t.cycle((4, 0x00002223))
    t.cycle()
    t.cycle()
    t.cycle(wb=(0, 0, 0, 0), cause=1)
    t.cycle(halted=True)


def main():
    trace = Trace()
    arithmetic(trace)
    redirects(trace)
    stalls(trace)
    compiler = [os.environ["SYLC"]] if os.environ.get("SYLC") else [
        "cargo", "run", "--quiet", "-p", "sylc", "--",
    ]
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as work:
        path = Path(work) / "pipeline_test.json"
        path.write_text(json.dumps(trace.steps), encoding="utf-8")
        subprocess.run(
            [*compiler, "sim", "examples/rv32/core.syl", "--top", "Rv32Core",
             "--backend", "cpu-ref", "--fail-on-x", "--stimulus", str(path)],
            cwd=ROOT, check=True,
        )
    print("PASS RV32IM pipeline timing and four-state checks")


if __name__ == "__main__":
    main()
