"""Protocol assertions over observed edge events. No design or scheduler imports."""

from collections import deque
from dataclasses import dataclass, field


class Violation(AssertionError):
    def __init__(self, code, *details):
        self.code = code
        super().__init__(code, *details)


def require(ok, code, *details):
    if not ok:
        raise Violation(code, *details)


def uint(value, bits=32):
    require(type(value) is int and 0 <= value < 1 << bits, "unknown-or-range", value, bits)
    return value


def handshake(valid, ready):
    return bool(uint(valid, 1) & uint(ready, 1))


class Bus:
    """Single beat per (client,txn), read snapshot at acceptance, explicit write ACK."""

    def __init__(self, memory=None):
        self.memory = {uint(k): uint(v, 8) for k, v in (memory or {}).items()}
        self.pending = {}

    def request(self, client, txn, addr, mask=0, data=0):
        key = uint(client), uint(txn)
        require(key not in self.pending, "duplicate-request", key)
        require(uint(addr) <= 0xfffffffc, "address-wrap", addr)
        if uint(mask, 4):
            uint(data)
            for offset in range(4):
                if mask >> offset & 1:
                    self.memory[addr+offset] = data >> (8*offset) & 255
            self.pending[key] = None
        else:
            self.pending[key] = sum(self.memory.get(addr+i, 0) << (8*i) for i in range(4))

    def response(self, client, txn, data=None):
        key = uint(client), uint(txn)
        require(key in self.pending, "orphan-response", key)
        expected = self.pending[key]
        if expected is not None:
            require(expected == uint(data), "read-data", key, expected, data)
        del self.pending[key]

    def finish(self):
        require(not self.pending, "bus-tail", self.pending)


@dataclass
class Transfer:
    src: int
    dst: int
    words: int
    data: int | None = None
    due: int | None = None


class Dma:
    """Independent copy contract. Arbitrary arbitration and backpressure."""

    def __init__(self, memory=None, channels=2, latency=1):
        require(0 < uint(channels, 8) and 0 < uint(latency, 8), "bad-config")
        self.bus = Bus(memory)
        self.channels = channels
        self.latency = latency
        self.active = {}
        self.cycle = 0

    def _select(self, cycle, client):
        require(uint(cycle, 64) >= self.cycle, "time-reversed", cycle)
        self.cycle = cycle
        require(uint(client, 8) < self.channels, "bad-client", client)
        return self.active.get(client)

    def start(self, cycle, client, src, dst, words):
        require(self._select(cycle, client) is None, "double-start", client)
        require((uint(src) | uint(dst)) & 3 == 0, "alignment", src, dst)
        self.active[client] = Transfer(src, dst, uint(words, 16))

    def request(self, cycle, client, write, addr, data=0):
        job = self._select(cycle, client)
        require(job and job.words and job.due is None, "unexpected-request", cycle, client)
        require(uint(write, 1) == (job.data is not None), "direction", cycle, client)
        require(addr == (job.dst if write else job.src), "address", cycle, client, addr)
        if write:
            require(uint(data) == job.data, "write-data", cycle, client, job.data, data)
        self.bus.request(client, 0, addr, 15 if write else 0, data)
        job.due = cycle + (1 if write else self.latency)

    def response(self, cycle, client, data=None):
        job = self._select(cycle, client)
        require(job and job.due is not None and cycle >= job.due, "unexpected-response", cycle, client)
        self.bus.response(client, 0, data)
        job.due = None
        if job.data is None:
            job.data = data
        else:
            job.data = None
            job.src = (job.src + 4) & 0xffffffff
            job.dst = (job.dst + 4) & 0xffffffff
            job.words -= 1

    def done(self, cycle, client):
        job = self._select(cycle, client)
        require(job and not job.words, "unexpected-done", cycle, client)
        del self.active[client]

    def finish(self):
        self.bus.finish()
        require(not self.active, "dma-tail", self.active)


@dataclass
class Entry:
    wake: bool
    write: bool
    deps: tuple
    slot: int | None
    seen: set = field(default_factory=set)
    due: int | None = None
    expected: int | None = None


class Monitor:
    """Events on one hart. Caller processes events in causal order within an edge."""

    def __init__(self, mul_latency=1, ports=1, source=False):
        require(uint(mul_latency) and uint(ports), "bad-config")
        self.latency, self.ports = mul_latency, ports
        self.source = source
        self.queue = deque()
        self.rows = {}
        self.live = {}
        self.used = set()
        self.awake = set()
        self.draining = set()
        self.cycle = -1
        self.writes = set()

    def observe(self, cycle, event, token, *, slot=None, deps=(), wake=False, write=False,
                mul=False, lhs=None, rhs=None, data=None, port=0, drain=False, source=None):
        at = cycle, event, token
        require(uint(cycle, 64) >= self.cycle, "time-reversed", at)
        if cycle != self.cycle:
            for key, row in self.live.items():
                require(row.due is None or row.due >= cycle, "late-completion", key, row.due)
            self.writes.clear()
            self.cycle = cycle
        require(isinstance(token, str) and token.strip(), "identity", at)
        if event == "accept":
            require(token not in self.used, "token-reuse", at)
            require(not self.source or isinstance(source, str) and source.strip(), "source", at)
            require(all(t in self.live or t in self.awake for t in deps), "dependency", at)
            if slot is not None:
                require(uint(slot) not in self.rows, "slot-busy", at)
                self.rows[slot] = token
            self.used.add(token)
            self.queue.append(token)
            self.live[token] = Entry(wake, write, tuple(deps), slot)
            return
        if event == "drain":
            require(token in self.draining, "orphan-drain", at)
            self.draining.remove(token)
            return
        require(token in self.live, "stale-token", at)
        row = self.live[token]
        require(slot is None or slot == row.slot, "wrong-slot", at)
        require(event not in row.seen, "duplicate", at)
        if event == "issue":
            require(all(t in self.awake for t in row.deps), "early-issue", at, row.deps)
            if mul:
                row.due = cycle + self.latency
                if lhs is not None or rhs is not None:
                    row.expected = uint(lhs) * uint(rhs) & 0xffffffff
        elif event == "complete":
            require("issue" in row.seen, "before-issue", at)
            require(row.due in (None, cycle), "early-completion", at, row.due)
            row.due = None
            if row.expected is not None or data is not None:
                result = uint(data)
                require(row.expected in (None, result), "product", at, row.expected, result)
                row.expected = result
        elif event in ("wake", "write"):
            require("complete" in row.seen, "before-complete", at)
            if event == "wake":
                self.awake.add(token)
            else:
                require(uint(port) < self.ports and port not in self.writes, "write-conflict", at)
                if row.expected is not None or data is not None:
                    result = uint(data)
                    require(row.expected in (None, result), "wrong-write", at, result)
                self.writes.add(port)
        elif event in ("kill", "commit"):
            if event == "commit":
                require(self.queue[0] == token, "out-of-order", at, self.queue[0])
                require("complete" in row.seen, "missing-completion", at)
                require(not row.wake or "wake" in row.seen, "missing-wake", at)
                require(not row.write or "write" in row.seen, "missing-write", at)
            else:
                self.awake.discard(token)
                if drain:
                    require("issue" in row.seen and "complete" not in row.seen, "invalid-drain", at)
                    self.draining.add(token)
            self.queue.remove(token)
            if row.slot is not None:
                del self.rows[row.slot]
            del self.live[token]
        else:
            raise Violation("unknown-event", at)
        row.seen.add(event)

    def finish(self):
        require(not self.live and not self.draining, "micro-tail", self.live, self.draining)


class Mul:
    """Age in advancement edges, independent of pipeline implementation."""

    def __init__(self, latency):
        require(uint(latency), "bad-config")
        self.latency = latency
        self.pending = deque()
        self.advances = 0
        self.cycle = 0

    def sample(self, *, req_valid, req_ready, rsp_valid, rsp_ready, req_token=None,
               req_lhs=None, req_rhs=None, rsp_token=None, rsp_value=None, kill_valid=0,
               kill_token=None, stall=0, flush=0, rst=0):
        cycle = self.cycle
        self.cycle += 1
        accept = handshake(req_valid, req_ready)
        deliver = handshake(rsp_valid, rsp_ready)
        clear = uint(flush, 1) | uint(rst, 1)
        blocked = uint(stall, 1)
        if clear:
            require(not req_ready and not rsp_valid, "reset-transfer", cycle)
            self.pending.clear()
            return
        killed = uint(kill_token) if uint(kill_valid, 1) else None
        if killed is not None:
            self.pending = deque(p for p in self.pending if p[0] != killed)
        due = bool(self.pending and self.pending[0][2] == self.advances)
        require(due == rsp_valid, "latency", cycle, due, rsp_valid)
        if due:
            expected = self.pending[0][:2]
            require((uint(rsp_token), uint(rsp_value)) == expected, "response", cycle, expected)
            if deliver:
                self.pending.popleft()
        advance = not blocked and (not due or deliver)
        if req_valid:
            uint(req_token)
            uint(req_lhs)
            uint(req_rhs)
            require(bool(req_ready) == (advance and killed != req_token), "admission", cycle)
        if accept:
            require(all(p[0] != req_token for p in self.pending), "duplicate-request", cycle)
            self.pending.append((req_token, req_lhs * req_rhs & 0xffffffff,
                                 self.advances + self.latency))
        self.advances += int(advance)

    def finish(self):
        require(not self.pending, "mul-tail", self.pending)


class Cfu:
    """One private counter and one resident operation per instance."""

    def __init__(self):
        self.count = 0
        self.cycle = 0
        self._clear()

    def _clear(self):
        self.resident = None
        self.offered = self.sent = self.returned = self.discard = False

    def sample(self, *, valid, ready, cmd_valid, cmd_ready, out_valid, out_ready,
               count, drained, tag=None, lhs=None, rhs=None, cmd_tag=None,
               cmd_lhs=None, cmd_rhs=None, out_tag=None, result=None,
               permit=0, respond=0, kill=0, local_reset=0, rst=0):
        cycle = self.cycle
        self.cycle += 1
        accept = handshake(valid, ready)
        fire = handshake(cmd_valid, cmd_ready)
        consume = handshake(out_valid, out_ready)
        for bit in (drained, permit, respond, kill, local_reset, rst):
            uint(bit, 1)
        available = self.resident is None and not (rst or kill or local_reset)
        require(ready == available, "cfu-admission", cycle)
        if rst:
            require(not accept and not cmd_valid and not out_valid, "reset-transfer", cycle)
            self._clear()
            self.count = 0
            return
        require(uint(count) == self.count, "count", cycle, self.count, count)
        if valid:
            uint(tag)
            uint(lhs)
            uint(rhs)
        if self.resident and not self.offered and (kill or local_reset):
            self._clear()
        if local_reset:
            if self.resident:
                self.discard = True
            else:
                self.count = 0
        if self.resident and permit:
            self.offered = True
        require(cmd_valid == (self.offered and not self.sent), "command-valid", cycle)
        if cmd_valid:
            require((uint(cmd_tag), uint(cmd_lhs), uint(cmd_rhs)) == self.resident,
                    "command", cycle, self.resident)
        if fire:
            self.sent = True
            self.count = (self.count + 1) & 0xffffffff
        if self.sent and respond:
            self.returned = True
        require(drained == (self.returned and self.discard), "drain", cycle)
        require(out_valid == (self.returned and not self.discard), "output-valid", cycle)
        if out_valid:
            t, a, b = self.resident
            require((uint(out_tag), uint(result)) == (t, (a+b+self.count) & 0xffffffff),
                    "cfu-result", cycle)
        if consume or drained:
            self._clear()
            if drained:
                self.count = 0
        if accept:
            require(not self.resident and not kill and not local_reset, "cfu-admission", cycle)
            self.resident = tag, lhs, rhs

    def finish(self):
        require(self.resident is None, "cfu-tail", self.resident)
