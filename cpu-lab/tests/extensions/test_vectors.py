"""Independent arithmetic and transaction models. Sample before the active edge."""
from random import Random

MASK = (1 << 32) - 1


def decode_vectors(seed):
    rng = Random(seed)
    for major in range(128):
        for minor in range(8):
            op = (major, minor)
            fields = (major << 25) | (minor << 12) | (rng.randrange(32) << 7)
            insn = fields | (rng.randrange(1024) << 15) | 11
            yield dict(insn=insn), dict(add=int(op == (0, 0)), div=int(op == (0, 1)),
                                        cfu0=int(op == (0, 2)), cfu1=int(op == (1, 2)))


def add_vectors(enabled, seed):
    def packed(a, b):
        pairs = zip(a.to_bytes(4, 'little'), b.to_bytes(4, 'little'))
        return int.from_bytes(bytes((x + y) % 256 for x, y in pairs), 'little')

    rng = Random(seed)
    vectors = [
        (11, 0xffffffff, 0x01010101, 0x8000ffff, 1),
        (0x01ff8f8b, 0x00ff0000, 0x00010000, 0x1234abcd, 0x89abcdef),
    ]
    for bit in range(32):
        vectors.append((11 ^ (1 << bit), 255, 1, 0xffff, 0x100))
    for index in range(96):
        word = rng.getrandbits(32)
        if index % 2:
            word = (word & 0x01ff8f80) | 11
        vectors.append((word, *(rng.getrandbits(32) for _ in range(4))))
    for word, a, b, c, d in vectors:
        match = word >> 25 == 0 and (word >> 12) % 8 == 0 and word % 128 == 11
        yield (dict(insn=word, lhs0=a, rhs0=b, lhs1=c, rhs1=d),
               dict(match0=int(match and enabled[0]), match1=int(match and enabled[1]),
                    illegal=int(not (match and any(enabled))),
                    result0=packed(a, b) if enabled[0] else 0,
                    result1=packed(c, d) if enabled[1] else 0))


def div_vectors(seed):
    rng = Random(seed)

    def step(**kwargs):
        drive = dict(rst=0, valid=0, tag=0, lhs=0, rhs=0, kill=0, advance=0, out_ready=0)
        drive.update(kwargs)
        return drive

    yield step(rst=1), {}
    cases = [(MASK, 0), (0, 0), (MASK, 1), (MASK, MASK), (MASK, 0x80000000), (11, 3)]
    cases += [(rng.getrandbits(32), rng.getrandbits(rng.randint(1, 32))) for _ in range(28)]
    for tag, (a, b) in enumerate(cases):
        yield step(valid=1, tag=tag, lhs=a, rhs=b), dict(ready=1, busy=0, out_valid=0)
        elapsed = 0
        while elapsed < 32:
            advance = rng.getrandbits(1)
            # Flush one frozen work-in-progress and reset another.
            kill = int(tag == 6 and elapsed == 8)
            rst = int(tag == 7 and elapsed == 9)
            drive = step(advance=advance if not kill else 0, kill=kill, rst=rst,
                         valid=1, tag=127, lhs=33, rhs=99, out_ready=1)
            yield drive, dict(ready=0, busy=1-rst, out_tag=tag, out_valid=0)
            if kill or rst:
                break
            elapsed += advance
        else:
            for ready in (0, 0, 1):
                kill = int(tag == 8 and ready)
                expected = dict(ready=0, busy=1, out_tag=tag, out_valid=1-kill,
                                result=a // b if b else MASK)
                yield step(out_ready=ready, kill=kill, advance=ready), expected
    yield step(), dict(ready=1, busy=0, out_valid=0)


class Device:
    def __init__(self):
        self.phase = 'idle'
        self.count = 0
        self.drop = False
        self.tag = 0

    def edge(self, x):
        y = dict(busy=int(self.phase != 'idle'), count=self.count, ready=0,
                 consume=0, drained=0, out_valid=0, cmd_valid=0)
        if self.phase == 'idle':
            if x['local_reset']:
                self.count = 0
            elif not x['kill']:
                y['ready'] = 1
                if x['valid']:
                    self.tag, self.a, self.b = x['tag'], x['lhs'], x['rhs']
                    self.phase = 'waiting'
            return y

        y.update(cmd_tag=self.tag, out_tag=self.tag, cmd_lhs=self.a, cmd_rhs=self.b)
        if self.phase == 'waiting':
            if x['local_reset'] or x['kill']:
                self.phase = 'idle'
                if x['local_reset']:
                    self.count = 0
                return y
            if not x['grant'] or x['grant_tag'] != self.tag:
                return y
            self.phase = 'offered'
            y['consume'] = 1

        if x['local_reset']:
            self.drop = True
        if self.phase == 'offered':
            y['cmd_valid'] = 1
            if not x['cmd_ready']:
                return y
            self.count = (self.count + 1) % (1 << 32)
            self.answer = (self.a + self.b + self.count) % (1 << 32)
            self.phase = 'inflight'
        if self.phase == 'inflight':
            if not x['respond']:
                return y
            self.phase = 'buffered'
        if self.drop:
            self.drop = False
            self.count = 0
            self.phase = 'idle'
            y['drained'] = 1
        else:
            y.update(out_valid=1, result=self.answer)
            if x['out_ready']:
                self.phase = 'idle'
        return y


def pair_vectors(seed):
    ports = [Device(), Device()]
    rng = Random(seed)

    def cycle(left=None, right=None, rst=0):
        drive, expected = dict(rst=rst), {}
        for i, (port, fields) in enumerate(zip(ports, (left, right))):
            x = dict(valid=0, tag=0, lhs=0, rhs=0, kill=0, grant=0, grant_tag=port.tag,
                     local_reset=0, cmd_ready=0, respond=0, out_ready=0)
            x.update(fields or {})
            drive.update({k+str(i): v for k, v in x.items()})
            if not rst:
                expected.update({k+str(i): v for k, v in port.edge(x).items()})
        return drive, expected

    yield cycle(rst=1)
    a = dict(valid=1, tag=3, lhs=MASK, rhs=3)
    b = dict(valid=1, tag=1, lhs=100, rhs=200)
    zero_wait = dict(grant=1, cmd_ready=1, respond=1, out_ready=1)
    # Mismatched ticket, then first-offer kill, retry with same numerical tag.
    yield cycle(a, b)
    yield cycle(dict(grant=1, grant_tag=1), zero_wait)
    yield cycle(dict(zero_wait, kill=1), b)
    yield cycle(a, dict(grant=1))
    yield cycle(dict(grant=1), dict(cmd_ready=1))
    # Losing permission after first offer and redirect cannot retract it.
    yield cycle(dict(kill=1), dict(respond=1))
    yield cycle(dict(kill=1, cmd_ready=1), dict(out_ready=1))
    yield cycle(dict(cmd_ready=1), b)
    yield cycle(dict(respond=1), zero_wait)
    yield cycle(dict(out_ready=1))
    # Reset while stalled. Let the peer wrap tags repeatedly while draining.
    yield cycle(a, b)
    yield cycle(dict(grant=1), zero_wait)
    yield cycle(dict(local_reset=1), b)
    yield cycle(dict(cmd_ready=1), zero_wait)
    for n in range(12):
        yield cycle(a, dict(b, tag=n % 4))
        yield cycle(a, zero_wait)
    yield cycle(dict(a, respond=1, out_ready=1))
    yield cycle(a, b)
    yield cycle(zero_wait, dict(grant=1, cmd_ready=1, respond=1))
    yield cycle(None, dict(local_reset=1, out_ready=1))
    yield cycle()

    # Reset on a previously stalled command's zero-latency handshake. Reset the
    # peer before its matching grant, and require no command from that port.
    yield cycle(a, b)
    yield cycle(dict(grant=1))
    yield cycle(dict(zero_wait, local_reset=1), dict(zero_wait, local_reset=1))
    yield cycle()
    # While waiting for a delayed response, drop visibility but keep the tag.
    yield cycle(a, b)
    yield cycle(dict(grant=1, cmd_ready=1), zero_wait)
    yield cycle(dict(local_reset=1))
    yield cycle(a)
    yield cycle(dict(respond=1), b)
    yield cycle(a, zero_wait)
    yield cycle(zero_wait)
    yield cycle()
    for _ in range(640):
        def random_inputs(port):
            return dict(valid=rng.getrandbits(1), tag=rng.randrange(4), lhs=rng.getrandbits(32),
                        rhs=rng.getrandbits(32), kill=int(rng.randrange(12) == 0),
                        grant=rng.getrandbits(1), grant_tag=rng.choice([port.tag, rng.randrange(4)]),
                        local_reset=int(rng.randrange(24) == 0), cmd_ready=rng.getrandbits(1),
                        respond=rng.getrandbits(1), out_ready=rng.getrandbits(1))
        yield cycle(*map(random_inputs, ports))
    yield cycle(zero_wait, zero_wait)
    yield cycle()
    if any(port.phase != 'idle' for port in ports):
        raise AssertionError("model failed to drain")
