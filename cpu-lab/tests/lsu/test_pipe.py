"""Two-depth registered issue tests with blocked replacement and flush."""
import argparse
from collections import Counter
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_lsu import Checks, Op, RAM, UART
from test_sim import Simulation


class PipeChecks(Checks):
    def __init__(self, out, lq, sq):
        self.sim = Simulation("cores/lsu/queue.syl", "PipedLsu", out, LQ=lq, SQ=sq)
        self.memory = {}
        self.events = Counter()
        self.lq = lq

    def run(self):
        a, b, c = (Op(i+1, RAM+i, 0, 0x80+i) for i in range(3))
        self.issue(a)
        self.issue(b)
        # b waits behind the blocked completion of a. The offered c cannot
        # overwrite it. Both bytes must be visible to the following load.
        for _ in range(9):
            assert not self.step(done=(a.tag, 0, 0), **c.drive())["ready"]
        self.finish(a)
        load = Op(4, RAM, 1, unsigned=1)
        self.issue(load)
        self.finish(b)
        self.step()
        self.finish(load, 0x8180)
        self.step(grant=1, head_valid=1, head_tag=a.tag)
        self.step(cmd=a, grant=1, head_valid=1, head_tag=b.tag)
        self.transact(a, 2)
        self.transact(b, 0, 4)
        assert self.step()["idle"]

        # Count LQ entries separately from the one unissued input register.
        first = Op(5, RAM+128)
        self.issue(first)
        for i in range(self.lq):
            self.issue(Op(6+i, RAM+4*i), cmd=first if i >= 2 else None)
        assert not self.step(cmd=first, **c.drive())["ready"]
        self.step(cmd=first, flush=1)
        self.step(cmd=first, cmd_ready=1, ack=1, rsp_valid=1, drain=1)
        assert self.step()["idle"]

        mmio = Op(61, UART)
        self.issue(mmio)
        self.step(flush=1, head_valid=1, head_tag=61)
        assert self.step()["idle"]
        self.issue(mmio)
        self.step()
        self.step(cmd=mmio, grant=1, head_valid=1, head_tag=61)
        self.step(cmd=mmio, flush=1)
        self.transact(mmio, 0, value=0x7f)
        self.finish(mmio, 0x7f)
        assert self.step()["idle"]
        self.sim.replay()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    for lq, sq in [(8, 8), (32, 16)]:
        PipeChecks(args.out / f"{lq}-{sq}", lq, sq).run()
