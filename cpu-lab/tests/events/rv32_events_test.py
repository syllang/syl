"""Run one paired RTL/native experiment through the existing RV32 test bridge."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "cpu-lab"), str(ROOT / "tests/rv32")]
import events
from driver_test import Driver, Simulation
from isa_test import Machine
from memory_test import Memory
from programs_test import directed
from rv32_differential_test import build, replay_native

SEED = 0x53594C


def retirement(order, pc, insn, next_pc, rd, value, cause, store):
    return events.commit(0, order, f"wb/{order}", pc, insn, next_pc,
                         gpr=[rd, value] if rd else None,
                         trap=None if cause is None else dict(cause=cause), store=store)


def logical(order, addr, mask, data):
    return dict(logical_store_id=f"store/{order}", byte_addr=addr, mask=mask, data=data)


def reference(image):
    memory = Memory(image)
    machine = Machine(memory.fetch, memory.transfer)
    for order in range(10000):
        retired = machine.step()
        a = retired.access
        store = logical(order, a.addr, a.wstrb, a.wdata) if a and a.wstrb and not retired.trap else None
        item = retirement(order, retired.pc, retired.insn, machine.pc, retired.rd, retired.data,
                      retired.trap, store)
        yield events.frame(order, arch=[item])
        if machine.halted:
            return
    raise AssertionError("oracle did not terminate")


class Capture(Simulation):
    def __init__(self, lib):
        super().__init__(lib, native=True)
        self.frames = []
        self.retirements = []

    def evaluate(self, clk, *, record=True):
        if not record:
            return super().evaluate(clk, record=False)
        p = self.p
        if not clk:
            super().evaluate(0)
            self.pre = {k: getattr(p, k) for k in self.inputs if k != "clk"}
            self.pre_outputs = {k: getattr(p, k) for k in self.outputs}
            return
        cycle, order = len(self.frames), len(self.retirements)
        debug, bus, arch = [], [], []
        store = None
        if events.fire(p.d_valid, p.d_ready):
            debug.append(events.debug(0, f"wb/{order}", "memory", transaction=f"d/{cycle}"))
            if p.d_wstrb and not p.d_fault:
                store = logical(order, p.d_addr, p.d_wstrb, p.d_wdata)
                bus.append(events.bus(0, **store))
        super().evaluate(1)
        if p.retire_valid:
            if self.retirements:
                self.retirements[-1]["next_pc"] = p.retire_pc
            cause = p.retire_cause if p.retire_trap else None
            item = retirement(order, p.retire_pc, p.retire_insn, p.retire_pc,
                                       p.retire_rd, p.retire_data, cause, store)
            self.retirements.append(item)
            arch.append(item)
        state = dict(pre=self.pre_outputs, post={k: getattr(p, k) for k in self.outputs})
        self.frames.append(events.frame(cycle, inputs=self.pre, debug=debug,
                                        arch=arch, bus=bus, state=state))


def replay_pins(library, path):
    sim = Simulation(library)
    try:
        with path.open() as trace:
            next(trace)
            for line in trace:
                row = json.loads(line)
                if "end" in row:
                    break
                for key, value in row["inputs"].items():
                    setattr(sim.p, key, value)
                for clk, phase in enumerate(("pre", "post")):
                    sim.evaluate(clk)
                    sample = {k: getattr(sim.p, k) for k in sim.outputs}
                    if sample != row["state"][phase]:
                        raise AssertionError((row["cycle"], phase, sample))
    finally:
        sim.close()


def main(directory):
    case = next(case for case in directed() if case.name == "pipeline")
    image = case.assemble(directory)
    tool = subprocess.check_output(["verilator", "--version"], text=True).strip()
    common = dict(image=hashlib.sha256(image).hexdigest(), seed=SEED, config=dict(case=case.name))
    ref = directory / "isa.jsonl"
    dut = directory / "rtl.jsonl"
    events.write(ref, events.header(design="RV32IM", model="isa_test", tool=sys.version, **common),
                 reference(image))
    library = build(directory, False)
    sim = Capture(library)
    try:
        stats = Driver(sim, case, image, SEED, True, None).run()
    finally:
        sim.close()
    events.write(dut, events.header(design="Rv32Core", model="RTL", tool=tool, **common),
                 sim.frames, drained=bool(sim.p.halted))
    report = events.compare(ref, dut, prefix=directory / "failure", require_bus=True)
    if not report["ok"] or report["matched"] != stats["retirements"] or not stats["stores"]:
        raise AssertionError(report)
    replay_pins(library, dut)
    replay_native(sim.stimulus, False, directory / "native_test.json", None, case.name)
    # One corrupted observation, with original raw pins retained as independent evidence.
    target = next(item for item in sim.retirements if item["gpr"])
    target["gpr"][1] ^= 1
    mutant = directory / "flip.jsonl"
    events.write(mutant, events.header(design="Rv32Core", model="flip", tool=tool, **common),
                 sim.frames)
    prefix = directory / "flip"
    diff = events.compare(ref, mutant, prefix=prefix, require_bus=True)
    if diff["code"] != "DIFF" or diff["field"] != "gpr" or not events.replay(prefix)["ok"]:
        raise AssertionError(diff)
    replay_pins(library, prefix / "actual.jsonl")
    print(json.dumps(dict(report=report, stats=stats, flip=diff, header=common)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if args.out:
        args.out.mkdir()
        main(args.out.resolve())
    else:
        with tempfile.TemporaryDirectory() as temporary:
            main(Path(temporary))
