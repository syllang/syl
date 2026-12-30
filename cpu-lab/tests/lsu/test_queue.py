"""Exercise both Parallax queue depths with real pressure, wrap and cancellation."""
import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_lsu import Checks, Op, RAM, UART
from test_sim import Simulation
from collections import Counter


class QueueChecks(Checks):
    def __init__(self, out, lq, sq):
        self.sim = Simulation("cores/lsu/queue.syl", "QueueLsu", out, LQ=lq, SQ=sq)
        self.memory = {a: 0 for a in range(RAM, RAM+4)}
        self.events = Counter()
        self.lq = lq
        self.sq = sq

    def stores(self):
        expected = self.memory.copy()
        ops = [Op(i+1, RAM+i%4, 0, 0x80+i) for i in range(self.sq)]
        for item in ops:
            self.issue(item)
            self.finish(item)
            item.store(expected)
        assert not self.step(**Op(100, RAM, 0, 1).drive())["ready"]
        load = Op(200, RAM)
        self.issue(load)
        self.step()
        self.finish(load, load.load(expected))
        # Authorize the complete prefix before allowing the first handshake.
        for i, item in enumerate(ops):
            self.step(grant=1, head_valid=1, head_tag=item.tag, cmd=ops[0] if i else None)
        self.step(flush=1, cmd=ops[0])
        for i, item in enumerate(ops):
            self.transact(item, i % 3, i % 2)
        assert self.memory == expected and self.step()["idle"]

    def loads(self):
        ops = [Op(i+1, RAM+i*4) for i in range(self.lq)]
        for i, item in enumerate(ops):
            self.issue(item, cmd=ops[0] if i >= 2 else None)
        assert not self.step(cmd=ops[0], **Op(100, RAM).drive())["ready"]
        assert not self.step(cmd=ops[0], **Op(101, RAM, 2, 1).drive())["ready"]
        # Wrap the head and replace the popped entries on subsequent dispatches.
        extra = [Op(i+100, RAM+0x100+i*4) for i in range(self.lq//2)]
        for i, item in enumerate(ops + extra):
            if i > 0:
                if i <= len(extra):
                    self.issue(extra[i-1])
                else:
                    self.step()
            self.transact(item, i%3, i%2, value=item.addr)
            self.finish(item, item.addr, stalls=1)
        assert self.step()["idle"]
        # Flush all waiting loads and drain just the offered one.
        for i, item in enumerate(ops):
            self.issue(item, cmd=ops[0] if i >= 2 else None)
        self.step(cmd=ops[0], cmd_ready=1, ack=1)
        self.step(flush=1, ack=1)
        self.issue(ops[0], ack=1)
        self.step(ack=1, rsp_valid=1, rsp_data=17, drain=1)
        self.step()
        self.transact(ops[0], 0, value=22)
        self.finish(ops[0], 22)
        assert self.step()["idle"]

    def mixed(self):
        store, dev, load = Op(31, RAM, 2, 44), Op(32, UART), Op(33, RAM)
        self.issue(store)
        self.finish(store, grant=1, head_tag=31, head_valid=1)
        self.issue(dev, cmd=store)
        self.issue(load, cmd=store, head_valid=1, head_tag=32)
        self.transact(store, 1)
        self.step(cmd=dev, grant=1, head_valid=1, head_tag=32)
        self.transact(dev, 0, value=42, flush=1)
        self.finish(dev, 42)
        assert self.step()["idle"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    for lq, sq in [(8, 8), (32, 16)]:
        checks = QueueChecks(args.out / f"{lq}-{sq}", lq, sq)
        checks.stores()
        checks.loads()
        checks.mixed()
        checks.sim.replay()
