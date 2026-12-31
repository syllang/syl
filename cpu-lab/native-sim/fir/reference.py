"""Independent signed-integer oracle. No Syl parser, generated layout or JIT."""
import struct

VALID = 1 << 12
RESET = 1 << 13
BOOST = 1 << 14


def stimulus(samples, stress=False):
    if not 1 <= samples <= 65536:
        raise ValueError("sample bound")
    words = [RESET] * 4
    seed = 0x5eed1234
    for i in range(samples):
        seed = (1664525 * seed + 1013904223) & 0xffffffff
        x = (seed >> 20) - 2048
        word = VALID | (x & 4095)
        if stress:
            if i < 8:
                word = VALID | ([2, 6, -2, -6, -2048, 2047, 2047, 2047][i] & 4095)
            if i % 11 == 8:
                word = 0
            if i % 73 == 24:
                word |= RESET
        words.append(word)
    words.extend([0] * 32)
    period = 9 if stress else 257
    return [word | (BOOST if (t // period) & 1 else 0) for t, word in enumerate(words)]


def quantize(dot):
    whole, rem = divmod(dot, 64)
    rounded = whole + int(rem > 32 or (rem == 32 and whole % 2))
    return min(2047, max(-2048, rounded))


class Pair:
    def __init__(self):
        self.z1 = self.z2 = self.phase = 0
        self.pending = None
        self.y = (0, 0)
        self.valid = False

    def edge(self, control, sample):
        # Observe before the rising edge, including old values on a reset edge.
        tagged = tuple((v & 4095) | (VALID if self.valid else 0) for v in self.y)
        trace = (sample, self.phase, *tagged)
        if control & RESET:
            self.__init__()
            return trace, (0, 0)
        out = tagged if self.phase and self.valid else (0, 0)
        self.phase ^= int(self.valid)
        self.valid = self.pending is not None
        if self.valid:
            self.y = self.pending
        self.pending = None
        if sample & VALID:
            x = (sample & 2047) - (sample & 2048)
            scale = 32 if control & BOOST else 16
            self.pending = tuple(quantize(scale * (2*self.z1 + sign*(x+self.z2)))
                                 for sign in (1, -1))
            self.z2, self.z1 = self.z1, x
        return trace, out


def frames(depth, words):
    # Work by levels, with new transport words invisible until the next edge.
    levels = [[Pair() for _ in range(2**d)] for d in range(depth)]
    incoming = [[0] * len(level) for level in levels]
    for word in words:
        incoming[0][0] = word & 8191
        probes = []
        transport = []
        for level, values in zip(levels, incoming, strict=True):
            children = []
            for pair, sample in zip(level, values, strict=True):
                probe, output = pair.edge(word, sample)
                probes.append(probe)
                children.extend(output)
            transport.append(children)
        incoming = [[0], *transport[:-1]]
        yield probes, transport[-1]


def packed(values):
    return struct.pack(f"<{len(values)}H", *values)


def observed(probes, leaves, debug):
    for i, probe in enumerate(probes, 1):
        if debug:
            for field, value in zip(("input", "phase", "low", "high"), probe):
                yield i, field, value
        band = 2*i - len(leaves)
        if band >= 0:
            yield i, "leaf-low", leaves[band]
            yield i, "leaf-high", leaves[band+1]


def check(paths, depth, words, debug):
    """Worker traces are contiguous slices of heap order for each cycle."""
    from contextlib import ExitStack
    count = 2**depth - 1
    counts = [0] * (count+1)
    with ExitStack() as stack:
        files = [stack.enter_context(path.open("rb")) for path in paths]
        for t, (probes, leaves) in enumerate(frames(depth, words)):
            for band, value in enumerate(leaves):
                counts[band] += int(bool(value & VALID))
            for i, name, expected in observed(probes, leaves, debug):
                # Invert the floor partition formula, including unequal blocks.
                f = files[(i * len(files) - 1) // count]
                got = f.read(2)
                if got != expected.to_bytes(2, "little"):
                    raise ValueError(f"cycle {t} node {i} {name} expected {expected:#x} got LE {got.hex()}")
        if any(f.read(1) for f in files):
            raise ValueError("extra trace bytes")
    return counts


def check_barriers(work, workers, cycles):
    """Reconstruct each wait interval from raw stamps, independently of Rust."""
    rows = [list(struct.iter_unpack("<QQ", (work / f"barrier{i}.bin").read_bytes()))
            for i in range(len(workers))]
    expected = cycles if len(workers) > 1 else 0
    if any(len(row) != expected for row in rows):
        raise ValueError("barrier length")
    last = [max(point[0] for point in frame) for frame in zip(*rows)]
    for i, (stats, row) in enumerate(zip(workers, rows)):
        idle = release = previous = 0
        for end, (a, b) in zip(last, row):
            if not previous <= a <= end <= b:
                raise ValueError(f"barrier ordering worker {i}")
            idle += end-a
            release += b-end
            previous = b
        if (stats["worker"], stats["barrier_samples"], stats["idle_ns"], stats["release_ns"]) != (
                i, expected, idle, release):
            raise ValueError(f"barrier accounting worker {i}")
