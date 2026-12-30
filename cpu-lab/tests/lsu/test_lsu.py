"""Independent little-endian byte memory and pre-edge protocol checks."""
import argparse
from pathlib import Path
import sys
from collections import Counter
from dataclasses import dataclass
import random

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_sim import Simulation

RAM = 0x80000000
UART = 0xbfd00000
MASK = 0xffffffff


@dataclass
class Op:
    tag: int
    addr: int
    size: int = 2
    data: int | None = None
    unsigned: int = 0

    def drive(self):
        return dict(valid=1, tag=self.tag, addr=self.addr, size=self.size, data=self.data or 0,
                    store=int(self.data is not None), unsigned_load=self.unsigned,
                    device=int(self.addr >= UART))

    def bytes(self):
        return range(self.addr, self.addr + (1 << self.size))

    def load(self, memory):
        raw = bytes(memory[a] for a in self.bytes())
        return int.from_bytes(raw, "little", signed=not self.unsigned) & MASK

    def store(self, memory):
        for i, address in enumerate(self.bytes()):
            memory[address] = self.data.to_bytes(4, "little")[i]

    def bus(self):
        mapped = {a: 0 for a in range(self.addr & ~3, (self.addr & ~3) + 4)}
        if self.data is not None:
            self.store(mapped)
        return dict(cmd_write=int(self.data is not None), cmd_addr=self.addr & ~3,
                    cmd_mask=sum(1 << (a % 4) for a in self.bytes()),
                    cmd_data=int.from_bytes(bytes(mapped.values()), "little"))


class Checks:
    def __init__(self, args):
        self.sim = Simulation("cores/lsu/lsu.syl", "Lsu", args.out)
        self.r = random.Random(args.seed)
        self.memory = {a: self.r.randrange(256) for a in range(RAM, RAM + 16)}
        self.events = Counter()

    def step(self, *, cmd=None, done=None, grant=0, drain=0, ack=0, fault=0, **inputs):
        obs = self.sim.tick(**inputs)
        expected = dict(consumed=grant, drained=drain, cmd_valid=int(cmd is not None),
                        done_valid=int(done is not None), rsp_ready=ack, store_error=fault)
        if cmd:
            expected.update(cmd.bus())
            if inputs.get("cmd_ready") and obs["cmd_write"] and not fault:
                # Bus model applies what it actually sees at one command handshake.
                for lane in range(4):
                    if obs["cmd_mask"] & (1 << lane):
                        self.memory[obs["cmd_addr"] + lane] = (obs["cmd_data"] >> (8*lane)) & 255
        if done:
            expected.update(done_tag=done[0], done_data=done[1], done_err=done[2])
        actual = {k: obs[k] for k in expected}
        assert actual == expected, (self.sim.cycle - 1, inputs, actual, expected)
        return obs

    def issue(self, op, **inputs):
        assert self.step(**op.drive(), **inputs)["ready"], op

    def finish(self, op, value=0, err=0, stalls=0, **inputs):
        for _ in range(stalls):
            self.step(done=(op.tag, value, err))
        self.step(done=(op.tag, value, err), done_ready=1, **inputs)

    def transact(self, op, delay, stalls=0, value=0, error=0, **first):
        for i in range(stalls):
            self.step(cmd=op, **(first if i == 0 else {}))
        self.step(cmd=op, cmd_ready=1, ack=1, rsp_valid=int(delay == 0), rsp_data=value,
                  rsp_err=error, **(first if stalls == 0 else {}))
        for i in range(delay):
            self.step(ack=1, rsp_valid=int(i == delay-1), rsp_data=value, rsp_err=error)
        self.events["same" if delay == 0 else "late"] += 1

    def directed(self):
        for addr in [RAM, UART]:
            for val in [None, 17]:
                for size in [1, 2, 3]:
                    op = Op(1, addr+1, size, val)
                    self.issue(op)
                    self.finish(op, err=1, head_valid=1, head_tag=1)
        # Redirect dominates first matching grant. Repeat with the same tag.
        for val in [None, 0xfa]:
            mmio = Op(7, UART+1, 0, val)
            for _ in range(3):
                self.issue(mmio)
                self.step(head_valid=1, head_tag=6, cmd_ready=1)
                self.step(head_valid=1, head_tag=7, flush=1, cmd_ready=1)
                assert self.step()["idle"]
            self.issue(mmio)
            self.step(cmd=mmio, head_valid=1, head_tag=7, grant=1)
            for _ in range(17):
                self.step(cmd=mmio, flush=1, head_valid=1, head_tag=7, addr=RAM, data=MASK)
            self.step(cmd=mmio, cmd_ready=1, ack=1, flush=1)
            self.step(ack=1, flush=1)
            self.step(ack=1, rsp_valid=1, rsp_data=0x9a00, flush=1)
            self.finish(mmio, 0xffffff9a if val is None else 0, stalls=3, flush=1)
            assert self.step()["idle"]
            self.issue(mmio)
            self.transact(mmio, 0, error=1, grant=1, head_valid=1, head_tag=7)
            self.finish(mmio, err=1)

        load = Op(9, RAM)
        self.issue(load)
        self.step(flush=1, cmd_ready=1)
        assert self.step()["idle"]
        for revoke in ["offered", "sent", "response", "zero"]:
            self.issue(load)
            self.step(cmd=load)
            for _ in range(4):
                self.step(cmd=load, flush=int(revoke == "offered"))
            same = int(revoke == "zero")
            self.step(cmd=load, cmd_ready=1, ack=1, flush=same, rsp_valid=same, drain=same)
            if not same:
                for _ in range(40):
                    assert not self.step(ack=1, flush=int(revoke == "sent"), **load.drive())["ready"]
                self.step(ack=1, flush=int(revoke == "response"), rsp_valid=1, rsp_err=1, drain=1)
            assert self.step()["idle"]
        self.issue(load)
        self.transact(load, 2, error=1)
        self.finish(load, err=1)

        # Refill on the reply edge, and preserve the second grant on a shift.
        a, b, c = (Op(i+1, RAM+i, 0, 31+i) for i in range(3))
        self.issue(a)
        self.finish(a, grant=1, head_valid=1, head_tag=a.tag)
        self.issue(b, cmd=a, cmd_ready=1, ack=1, rsp_valid=1)
        self.finish(b)
        self.issue(c)
        self.finish(c)
        self.step(grant=1, head_valid=1, head_tag=b.tag)
        self.step(cmd=b, cmd_ready=1, ack=1, rsp_valid=1, grant=1, head_valid=1, head_tag=c.tag)
        self.step(cmd=c, cmd_ready=1, ack=1, rsp_valid=1, rsp_err=1, fault=1)
        assert self.step()["idle"]

        # A committed head with an uncommitted tail survives a squash selectively.
        self.issue(a)
        self.finish(a)
        self.issue(b)
        self.finish(b, grant=1, head_valid=1, head_tag=a.tag)
        self.step(cmd=a, flush=1, head_valid=1, head_tag=b.tag)
        self.transact(a, 4, 2)
        assert self.step()["idle"]

    def trial(self, index):
        def sample(tag, store):
            size = self.r.randrange(3)
            addr = RAM + self.r.choice([0, 0, 0, 4]) + (self.r.randrange(4) >> size << size)
            return Op(tag, addr, size, self.r.getrandbits(32) if store else None, self.r.randrange(2))

        a, b, load = sample(1, True), sample(2, True), sample(3, False)
        if index == 0:
            a, b, load = Op(1, RAM, 2, 0xdeadbeef), Op(2, RAM+1, 0, 0xab), Op(3, RAM)
        if index == 1:
            a, b, load = Op(1, RAM, 1, 0xbeef), Op(2, RAM+1, 0, 0xab), Op(3, RAM)
        speculative = self.memory.copy()
        for store in (a, b):
            self.issue(store)
            self.finish(store, stalls=self.r.randrange(3))
            store.store(speculative)
        assert not self.step(**sample(3, True).drive())["ready"]
        self.issue(load)
        remaining = set(load.bytes()) - set(a.bytes()) - set(b.bytes())
        if remaining:
            self.events["miss" if len(remaining) == len(load.bytes()) else "partial"] += 1
            self.transact(load, self.r.randrange(5), self.r.randrange(4),
                          Op(0, load.addr & ~3).load(self.memory))
        else:
            self.events["full"] += 1
        self.finish(load, load.load(speculative), stalls=self.r.randrange(4))
        before = self.memory.copy()
        if self.r.randrange(4):
            self.step(grant=1, head_valid=1, head_tag=a.tag)
            self.step(cmd=a, grant=1, head_valid=1, head_tag=b.tag)
            self.step(cmd=a, flush=1)
            for op in (a, b):
                self.transact(op, self.r.randrange(5), self.r.randrange(4))
            assert speculative == self.memory
        else:
            self.step(flush=1, head_valid=1, head_tag=a.tag)
            assert before == self.memory
        assert self.step()["idle"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True)
    parser.add_argument("--seed", type=int, default=141208)
    parser.add_argument("--trials", type=int, default=256)
    args = parser.parse_args()
    checks = Checks(args)
    checks.directed()
    for idx in range(args.trials):
        checks.trial(idx)
    print("PASS byte model", vars(args), checks.events, flush=True)
    checks.sim.replay()
