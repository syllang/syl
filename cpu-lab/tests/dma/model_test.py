"""Generate a reproducible external memory transcript without reading the RTL."""

from collections import Counter, deque
from dataclasses import dataclass
from random import Random

INPUTS = dict(rst=1, start=1, channel=8, src=32, dst=32, words=16,
              req_ready=1, rsp_valid=1, rsp_id=8, rsp_data=32)
OUTPUTS = dict(ready=1, busy=None, done=None, req_valid=1, req_id=8,
               req_write=1, req_addr=32, req_data=32, rsp_ready=1)


@dataclass(frozen=True)
class Job:
    channel: int
    src: int
    dst: int
    words: int


@dataclass(frozen=True)
class Pending:
    issued: int
    earliest: int
    value: int


class Transcript:
    """Queued word addresses and accepted bus transactions define the oracle."""

    def __init__(self, n, policy, latency, seed):
        self.n = n
        self.policy = policy
        self.latency = latency
        self.random = Random(seed)
        self.data = Random(seed + 1)
        self.counts = Random(seed + 2)
        self.frames = []
        self.stats = Counter()
        self.initial = {}
        self.expected = {}
        self.memory = {}
        self.reset()

    def reset(self):
        self.queues = {}
        self.pending = {}
        self.read_data = {}
        self.done = 0
        self.next_index = 0
        self.held = None
        self.response = None

    def job(self, i, count, base):
        # Deliberately disjoint ranges. Expected memory comes from bulk copies,
        # independent of the beat scheduler and the bus transcript.
        job = Job(i, base, base + 0x40000000, count)
        for k in range(-1, count + 1):
            for a in (job.src, job.dst):
                addr = a + k * 4
                if addr in self.initial:
                    raise AssertionError(f"overlapping fixture {addr:x}")
                value = self.data.getrandbits(32)
                self.initial[addr] = self.memory[addr] = self.expected[addr] = value
        for k in range(count):
            self.expected[job.dst + 4 * k] = self.initial[job.src + 4 * k]
        return job

    def state(self):
        return dict(busy=sum(1 << lane for lane in self.queues), done=self.done)

    def tick(self, job=None, allow=True, response=None, reset=False):
        t = len(self.frames)
        if reset:
            self.reset()
        if self.response is None:
            self.response = response
        rid = self.response
        drive = dict(rst=int(reset), start=int(job is not None), channel=255,
                     src=0, dst=0, words=0, req_ready=int(allow),
                     rsp_valid=int(rid is not None), rsp_id=255, rsp_data=0)
        if job is not None:
            drive.update(vars(job))
        if rid is not None:
            drive.update(rsp_id=rid, rsp_data=self.pending[rid].value)

        contenders = self.queues.keys() - self.pending.keys()
        self.stats["contention"] += len(contenders) > 1
        owner = self.held
        if owner is None and contenders:
            owner = min(contenders, key=lambda i: (i - self.next_index) % self.n)
            self.stats["rotated"] += owner != min(contenders)

        ready = job is not None and job.channel < self.n and job.channel not in self.queues and not reset
        take = rid is not None and t >= self.pending[rid].earliest
        before = dict(**self.state(), req_valid=int(owner is not None),
                      ready=int(ready), rsp_ready=int(take))
        self.done = 0
        self.held = None
        if owner is not None:
            source, dest = self.queues[owner][0]
            write = owner in self.read_data
            addr = dest if write else source
            before.update(req_id=owner, req_addr=addr, req_write=int(write))
            if write:
                before["req_data"] = self.read_data[owner]
            if allow:
                if write:
                    self.memory[addr] = self.read_data[owner]
                self.pending[owner] = Pending(t, t + (1 if write else self.latency),
                                              0 if write else self.memory[addr])
                self.stats["writes" if write else "reads"] += 1
                if self.policy == "rr":
                    self.next_index = (owner + 1) % self.n
            else:
                self.stats["stalled"] += 1
                self.held = owner

        if take:
            self.stats["reordered"] += self.pending[rid].issued > min(
                p.issued for p in self.pending.values())
            pending = self.pending.pop(rid)
            if rid in self.read_data:
                del self.read_data[rid]
                self.queues[rid].popleft()
                if not self.queues[rid]:
                    del self.queues[rid]
                    self.done |= 1 << rid
            else:
                self.read_data[rid] = pending.value
            self.response = None
        elif rid is not None:
            self.stats["early"] += 1

        if ready:
            lane = job.channel
            if job.words:
                self.queues[lane] = deque((job.src + 4*k, job.dst + 4*k)
                                          for k in range(job.words))
            else:
                self.done |= 1 << lane
            self.stats["accepted"] += 1
        elif job is not None:
            self.stats["blocked"] += 1
        self.frames.append((drive, before, self.state()))
        return ready

    def drain(self, jobs=()):
        todo = deque(jobs)
        for _ in range(200000):
            if not (todo or self.queues or self.pending):
                self.tick()
                return
            rng = self.random
            rid = rng.choice(sorted(self.pending)) if self.pending and rng.randrange(4) else None
            if self.tick(todo[0] if todo else None, bool(rng.randrange(3)), rid):
                todo.popleft()
        raise AssertionError("reference progress timeout")

    def generate(self):
        self.tick(reset=True)
        self.tick(Job(255, 0, 0, 1))  # invalid selector
        self.tick(Job(0, 0, 0, 0))
        # Discard only an outstanding read under a coordinated reset.
        self.tick(Job(0, 0x1000, 0x2000, 65535))
        self.initial[0x1000] = self.memory[0x1000] = self.expected[0x1000] = 0x8675309
        self.tick()
        self.tick(reset=True)
        # First competing requests arrive together, after index 0 has won.
        self.tick(self.job(0, 3, 0x3000))
        self.tick()
        for _ in range(1, self.latency):
            self.tick(response=0)
        second = self.job(1, 2, 0x4000) if self.n > 1 else None
        self.tick(second, response=0)
        self.tick()
        if second:
            self.tick()
            self.tick(response=0 if self.policy == "rr" else 1)
        self.drain()

        # Highest index is stalled when lower priority numbers arrive.
        for i in reversed(range(self.n)):
            self.tick(self.job(i, 4 + i % 3, 0x10000 + i * 256), allow=False)
        for _ in range(5):
            self.tick(allow=False)
        self.drain([self.job(i % self.n, self.counts.randint(1, 8), 0x40000 + i * 128)
                    for i in range(12)])
        if self.memory != self.expected:
            raise AssertionError("software bus transactions disagree with bulk copy")
        for name in ["blocked", "stalled", "reads", "writes"]:
            if not self.stats[name]:
                raise AssertionError("missing coverage " + name)
        if self.n > 1 and not (self.stats["reordered"] and self.stats["contention"]):
            raise AssertionError("no reordered completions or contention")
        if self.n > 1 and self.policy == "rr" and not self.stats["rotated"]:
            raise AssertionError("round robin never differed from fixed priority")
        if self.latency > 1 and not self.stats["early"]:
            raise AssertionError("no early response offered")
        return self
