"""Generate pre-edge and post-edge oracle for an eight-row 2R1W register file."""

import json
import random
from pathlib import Path

rng = random.Random(2026)
steps = []
words = [0] * 8
saved = [0, 0]


def pack(values, width):
    return "".join(f"{value:0{width}b}" for value in reversed(values))


def sample(address):
    return dict(async_data=pack([words[i] for i in address], 32), sync_data=pack(saved, 32))


for cycle in range(128):
    reset = cycle in (0, 64)
    enable = cycle in (0, 1) or bool(rng.randrange(2))
    write = cycle in (0, 1) or bool(rng.randrange(2))
    address = 1 if cycle in (0, 1) else rng.randrange(8)
    data = rng.randrange(1, 2**32)
    reads = [address, 0 if cycle < 2 else rng.randrange(8)]
    inputs = dict(rst=int(reset), wen=int(write), en=int(enable), waddr=address,
                  wdata=data, raddr=pack(reads, 3))
    if cycle:
        steps.append(dict(drive=inputs, expect=sample(reads)))
    if reset:
        words = [0] * 8
        saved = [0, 0]
    else:
        if enable:
            saved = [words[i] for i in reads]
        if write and address:
            words[address] = data
    edge = dict(clocks=["clk"], expect=sample(reads))
    if cycle == 0:
        edge["drive"] = inputs
    steps.append(edge)

Path("small_vectors_test.json").write_text(json.dumps(steps), encoding="ascii")
