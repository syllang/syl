"""Generate identical seeded stimuli for the Syl simulator and Icarus."""
from itertools import combinations
import json
import random
from pathlib import Path

rng = random.Random(2026)
words = [0] * 64
steps = []
vectors = []


def pack(items, width):
    return ''.join(f'{x:0{width}b}' for x in reversed(items))


for cycle in range(256):
    rst = int(cycle in (0, 128))
    mask = 0 if rst else 31 if cycle in (1, 2) else rng.randrange(32)
    wa = [0, 63, 31, 32, 1] if cycle == 1 else rng.sample(range(64), 5)
    wd = [rng.getrandbits(32) for _ in wa]
    ra = wa + rng.choices(range(64), k=3) if cycle % 2 else rng.choices(range(64), k=8)
    inputs = dict(rst=str(rst), wen=f'{mask:05b}', waddr=pack(wa, 6),
                  wdata=pack(wd, 32), raddr=pack(ra, 6))
    before = pack([words[i] for i in ra], 32)
    if rst:
        words = [0] * 64
    else:
        for i, addr in enumerate(wa):
            if (mask >> i) & 1 and addr != 0:
                words[addr] = wd[i]
    after = pack([words[i] for i in ra], 32)
    if cycle:
        steps.append(dict(drive=inputs, expect=dict(rdata=before)))
        steps.append(dict(clocks=['clk'], expect=dict(rdata=after)))
    else:
        steps.append(dict(drive=inputs, clocks=['clk'], expect=dict(rdata=after)))
    vectors.append(''.join(inputs.values()) + before + after)

Path('steps_test.json').write_text(json.dumps(steps))
Path('vectors_test.bin').write_text('\n'.join(vectors) + '\n')
for a, b in combinations(range(5), 2):
    for address in (0, 33):
        wa = [0] * 5
        wa[a] = wa[b] = address
        collision = [
            steps[0],
            dict(drive=dict(rst=0, wen=(1 << a) | (1 << b), waddr=pack(wa, 6)),
                 clocks=['clk']),
        ]
        Path(f'collision_{a}_{b}_{address}_test.json').write_text(json.dumps(collision))
