"""Synchronous and combinational register files share the write transaction oracle."""
import itertools
import random
from replay_test import bits, packed, replay


def verify(n, w, r, k, sync, bypass, seed, synth):
    rng = random.Random(seed)
    a = (n-1).bit_length()
    frames = []
    rows = [0]*n
    held = [0]*r

    def drive(reset, enable, wa, wd, ra):
        return dict(rst=bits(reset, 1), wen=bits(enable, k), waddr=packed(wa, a),
                    wdata=packed(wd, w), raddr=packed(ra, a))

    for t in range(80):
        reset = t in (0, 40)
        enabled = (1 << k)-1 if t < 4 or reset else rng.getrandbits(k)
        wa = rng.sample(range(n), k)
        if t == 1:
            wa = list(range(k))
        if t == 2:
            wa = list(range(n-k, n))
        wd = [rng.getrandbits(w) for _ in wa]
        ra = (wa + [0] + rng.choices(range(n), k=r))[:r] if t % 3 else rng.choices(range(n), k=r)
        if t == 1:
            ra = [0]*r
        inputs = drive(reset, enabled, wa, wd, ra)
        old = [rows[i] for i in ra]
        for i, addr in enumerate(wa):
            if addr and (enabled >> i) & 1:
                rows[addr] = wd[i]
        sampled = [rows[i] for i in ra] if bypass else old
        before = dict(rdata=packed(held if sync else sampled, w))
        if reset:
            rows = [0]*n
        held = [0]*r if reset else sampled
        # Comb bypass still observes asserted inputs while reset clears state.
        now = rows.copy()
        if bypass:
            for i, addr in enumerate(wa):
                if addr and (enabled >> i) & 1:
                    now[addr] = wd[i]
        after = dict(rdata=packed(held if sync else [now[i] for i in ra], w))
        frames.append((inputs, before if t else {}, after))
    bad = []
    for i, j in itertools.combinations(range(k), 2):
        bad.append((drive(0, (1 << i) | (1 << j), [i+1]*k, [7]*k, [0]*r), 'PRF write collision'))
    if k > 1:
        bad.append((drive(0, 3, [0]*k, [7]*k, [0]*r), 'PRF write collision'))
    if n < (1 << a):
        bad.append((drive(0, 1, [n]*k, [7]*k, [0]*r), 'RF write out of range'))
        bad.append((drive(0, 0, [0]*k, [7]*k, [n]+[0]*(r-1)), 'RF read out of range'))
    replay('rf.syl', 'RegisterFile', frames, dict(N=n, W=w, R=r, K=k, SYNC_READ=sync, BYPASS=bypass),
           failures=bad, synth=synth)


def registers(seed, synth):
    for geometry in [(64, 32, 8, 5, False, False), (32, 32, 2, 1, False, False),
                     (32, 32, 2, 1, True, False), (40, 32, 2, 1, True, True),
                     (6, 16, 2, 2, False, True)]:
        verify(*geometry, seed, synth)
