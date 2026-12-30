"""The same ordered request queues feed all physical mappings."""
from collections import deque
import random
from replay_test import bits, packed, replay, SRC


def transactions(seed):
    rng = random.Random(seed)
    readers = [deque(), deque()]
    writers = [deque(), deque()]
    for i in range(104):
        for lane in range(2):
            addr = (i + lane * (i % 4)) % 16 if i < 40 else rng.randrange(16)
            readers[lane].append(addr)
            writers[lane].append((addr, rng.getrandbits(32), i % 16))
    return readers, writers


def verify(mode, bypass, seed, synth):
    readers, writers = transactions(seed)
    memory = [None]*16
    frames = []
    pending = [None, None]
    accepted = [0]*4
    retries = [0]*4
    collisions = 0

    def tick(ra, wa, reset=False):
        nonlocal pending, collisions
        re = sum(1 << i for i, a in enumerate(ra) if a is not None)
        we = sum(1 << i for i, a in enumerate(wa) if a is not None)
        addr = [x or 0 for x in ra]
        writes = [x or (0, 0, 0) for x in wa]
        pins = dict(rst=bits(reset, 1), ren=bits(re, 2), ra=packed(addr, 4), wen=bits(we, 2),
                    wa=packed([x[0] for x in writes], 4), wd=packed([x[1] for x in writes], 32),
                    mask=packed([x[2] for x in writes], 4))
        r, w = 0, 0
        busy = set()
        if not reset:
            for i in range(2):
                if ra[i] is not None:
                    bank = ('r', (ra[i] & 1) if mode == 1 else i)
                    if bank not in busy:
                        r |= 1 << i
                        busy.add(bank)
                if wa[i] is not None:
                    bank = ('w', (wa[i][0] & 1) if mode == 1 else 0)
                    if bank not in busy:
                        w |= 1 << i
                        busy.add(bank)

        def sample():
            valid = sum(1 << i for i, x in enumerate(pending) if x is not None)
            return dict(rack=bits(r, 2), wack=bits(w, 2), valid=bits(valid, 2),
                        data=packed([x or 0 for x in pending], 32))

        before = sample()
        previous = memory.copy()
        for i, (a, value, mask) in enumerate(writes):
            if w & (1 << i):
                if memory[a] is None and mask != 15:
                    raise ValueError('partial initialization')
                byte_mask = sum(255 << (8*b) for b in range(4) if mask & (1 << b))
                memory[a] = ((memory[a] or 0) & ~byte_mask) | (value & byte_mask)
        pending = [None, None]
        for i, a in enumerate(addr):
            if r & (1 << i):
                if previous[a] is None:
                    raise ValueError('read before initialization')
                collisions += any(w & (1 << j) and a == wr[0] for j, wr in enumerate(writes))
                pending[i] = (memory if bypass else previous)[a]
        frames.append((pins, before if frames else {}, sample()))
        return r, w

    tick([None]*2, [None]*2, True)
    for i in range(16):
        tick([None]*2, [(i, 0x98765432 ^ i, 15), None])
    # Every rejected transaction remains at the front of its queue.
    for _ in range(300):
        if not any(readers + writers):
            break
        r, w = tick(*[[q[0] if q else None for q in pair] for pair in (readers, writers)])
        for i, q in enumerate(readers + writers):
            if q:
                if (r | (w << 2)) & (1 << i):
                    q.popleft()
                    accepted[i] += 1
                else:
                    retries[i] += 1
    if accepted != [104]*4 or not retries[3] or not collisions or (mode == 1 and not retries[1]):
        raise AssertionError((accepted, retries, collisions))
    print('  queued', len(frames)-17, 'edges, accepted', accepted, 'retry', retries,
          'collisions', collisions, flush=True)
    tick([0, 1], [(2, 0, 15)]*2, True)
    for i in range(16):
        tick([i, i ^ 1], [None, None])
    tick([None]*2, [None]*2)
    replay('banks.syl', 'StorageRam', frames, dict(MODE=mode, BYPASS=bypass),
           macro=f'StorageRam.gen_if_3.gen_if_2.ip={SRC / "macro.py"}' if mode == 2 else None,
           extra=[SRC / 'macro.sv'] if mode == 2 else [], synth=synth)


def ram(seed, synth):
    for mode in range(3):
        for bypass in (False, True):
            verify(mode, bypass, seed, synth)
