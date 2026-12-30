"""Pin-level scoreboard independent of arbitration policy and latency."""
from collections import defaultdict, deque

ADDR = ("id", "addr", "len", "size", "burst")
FIELDS = {"ar": ADDR, "aw": ADDR, "w": ("data", "strb", "last"),
          "r": ("id", "data", "resp", "last"), "b": ("id", "resp")}


def payload(pins, port, channel):
    return tuple(pins[port + "_" + channel + k] for k in FIELDS[channel])


def fire(pins, port, channel):
    key = port + "_" + channel
    return pins[key + "valid"] and pins[key + "ready"]


def drive(pins, port, channel, packet):
    if packet is None:
        return
    key = port + "_" + channel
    pins[key + "valid"] = 1
    for field, value in zip(FIELDS[channel], packet, strict=True):
        pins[key + field] = value


def read_beat(addr, beat, size, last, width):
    data = ((addr + (beat << size)) * 0x9E3779B1) % (1 << width)
    return data, (0, 2, 3)[(addr >> 10) % 3], int(last)


def write_status(addr):
    return (3, 0, 2)[(addr >> 10) % 3]


class Monitor:
    def __init__(self, width, bits):
        self.width, self.bits = width, bits
        self.held = {}
        self.pending = defaultdict(int)
        self.queue = defaultdict(deque)
        self.high = defaultdict(int)
        self.routes = []
        self.orders = set()

    def require(self, condition, key, reason, txn):
        if not condition:
            raise AssertionError((self.cycle, key, reason, txn))

    def sample(self, cycle, pins):
        self.cycle = cycle
        if pins["rst"]:
            self.__init__(self.width, self.bits)
            return
        for p in ("a", "b", "mem"):
            for c in FIELDS:
                key = p + "_" + c
                v = pins[key + "valid"]
                x = payload(pins, p, c)
                if key in self.held:
                    self.require(v and x == self.held.pop(key), key, "stall", x)
                if v and not pins[key + "ready"]:
                    self.held[key] = x
        # Responses must already be justified before the acceptance edge.
        for p in ("a", "b", "mem"):
            for c in ("r", "b"):
                key = p + "_" + c
                if not pins[key + "valid"]:
                    continue
                x = payload(pins, p, c)
                q = self.queue[key, x[0]]
                self.require(q, key, "unexpected ID or duplicate", x)
                if c == "r":
                    self.require(q[0][-1] == x[-1], key, "LAST", x)
                self.require(q[0] == x, key, "order/data/status", x)
                if not fire(pins, p, c):
                    continue
                q.popleft()
                if p == "mem":
                    dest = "ab"[x[0] >> self.bits]
                    local = x[0] % (1 << self.bits)
                    self.queue[dest + "_" + c, local].append((local, *x[1:]))
                    self.routes.append((cycle, c, x[0]))
                elif c == "b" or x[-1]:
                    self.pending[p, "ar" if c == "r" else "aw"] -= 1

        for p in ("a", "b"):
            for c in ("ar", "aw", "w"):
                if not fire(pins, p, c):
                    continue
                x = payload(pins, p, c)
                if c != "w":
                    self.pending[p, c] += 1
                    self.high[p, c] = max(self.high[p, c], self.pending[p, c])
                    self.require(self.pending[p, c] <= 2, p + "_" + c, "credit", x)
                self.queue[p, c].append(x)

        for c in ("ar", "aw"):
            if not fire(pins, "mem", c):
                continue
            token, addr, length, size, burst = payload(pins, "mem", c)
            source = "ab"[token >> self.bits]
            packet = (token % (1 << self.bits), addr, length, size, burst)
            q = self.queue[source, c]
            self.require(q and q.popleft() == packet, "mem_" + c, "route", packet)
            if c == "ar":
                replies = self.queue["mem_r", token]
                if replies:
                    self.orders.add("r")
                for beat in range(length + 1):
                    replies.append((token, *read_beat(addr, beat, size, beat == length, self.width)))
            else:
                self.queue["aw"].append((token, source, addr, length, cycle))
        if fire(pins, "mem", "w"):
            self.queue["w"].append((payload(pins, "mem", "w"), cycle))
        while self.queue["aw"] and self.queue["w"]:
            token, source, addr, left, aw_cycle = self.queue["aw"][0]
            x, w_cycle = self.queue["w"].popleft()
            self.require(x[2] == int(left == 0), "mem_w", "LAST", (token, x))
            beats = self.queue[source, "w"]
            self.require(beats and beats.popleft() == x, "mem_w", "route", (token, x))
            if left:
                self.queue["aw"][0] = (token, source, addr, left - 1, aw_cycle)
            else:
                self.queue["aw"].popleft()
                replies = self.queue["mem_b", token]
                if replies:
                    self.orders.add("b")
                replies.append((token, write_status(addr)))
                self.orders.add("w-first" if w_cycle < aw_cycle else "aw-first")

    def drained(self):
        return not (self.held or any(self.pending.values()) or any(self.queue.values()))
