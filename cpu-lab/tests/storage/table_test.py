"""Two independent writers on a masked six-row table."""
import random
from replay_test import bits, packed, replay


def verify(policy, sync, bypass, seed, synth):
    rng = random.Random(seed)
    rows = [0]*6
    frames = []
    saved = [0, 0], 0
    rejected = 0
    merges = 0
    for t in range(120):
        reset = t in (0, 80)
        enable = 3 if 0 < t < 64 else rng.randrange(4)
        wa = [t % 6, t % 6] if t < 32 else [rng.randrange(8) for _ in range(2)]
        wd = [rng.getrandbits(16) for _ in range(2)]
        mask = [rng.getrandbits(16) for _ in range(2)]
        if t % 4 == 1:
            mask[1] = 65535 ^ mask[0]
        if t % 4 == 2:
            mask[0] = 0
        ra = wa if t % 3 else [rng.randrange(8) for _ in range(2)]
        drive = dict(rst=bits(reset, 1), wen=bits(enable, 2), waddr=packed(wa, 3),
                     wdata=packed(wd, 16), mask=packed(mask, 16), raddr=packed(ra, 3))
        oob = sum((enable & (1 << i)) for i, a in enumerate(wa) if a >= 6)
        same = enable == 3 and wa[0] == wa[1] and not oob
        conflict = same and (policy == 0 or (policy == 2 and bool(mask[0] & mask[1])))
        rejected += int(conflict)
        merges += int(same and policy == 2 and not conflict)

        def apply():
            result = rows.copy()
            for i, a in enumerate(wa):
                if conflict or a >= 6 or not (enable & (1 << i)) or (same and policy == i == 1):
                    continue
                result[a] = (result[a] & ~mask[i]) | (wd[i] & mask[i])
            return result

        def read():
            state = apply() if bypass else rows
            return ([state[a] if a < 6 else 0 for a in ra],
                    sum(1 << i for i, a in enumerate(ra) if a >= 6))

        def sample():
            data, invalid = saved if sync else read()
            return dict(rdata=packed(data, 16), invalid=bits(invalid, 2),
                        conflict=bits(conflict, 1), oob=bits(oob, 2))

        before = sample()
        saved = ([0, 0], 0) if reset else read()
        rows = [0]*6 if reset else apply()
        frames.append((drive, before if t else {}, sample()))
    if (policy != 1 and not rejected) or (policy == 2 and not merges):
        raise AssertionError((policy, rejected, merges))
    replay('table.syl', 'DualTable', frames, dict(POLICY=policy, SYNC_READ=sync, BYPASS=bypass),
           synth=synth)


def tables(seed, synth):
    for policy in range(3):
        for sync, bypass in ((False, False), (True, False), (True, True)):
            verify(policy, sync, bypass, seed, synth)
