"""External memory with deterministic stalls, held responses and independent arbitration."""

from random import Random

from sim import check, known


def copy_driver(n, seed):
    random = Random(seed)
    yield {'rst': 1}
    pending = {}
    selected = None
    starts = [(i, 4) for i in reversed(range(n))] + [(0, 0)]
    for cycle in range(1, 300):
        if not starts and not pending:
            # One idle edge exposes spurious tail transfers.
            row = yield {}
            if not row['pre']['busy']:
                return
        if selected is None and pending and (cycle < 6 or random.randrange(3)):
            selected = random.choice(sorted(pending))
        ch, words = starts[0] if starts else (0, 0)
        row = yield dict(start=int(bool(starts)), channel=ch, words=words,
                         src=64*ch, dst=4096+64*ch, req_ready=int(random.randrange(4) != 0),
                         rsp_valid=int(selected is not None), rsp_id=selected or 0,
                         rsp_data=pending.get(selected, 0))
        p = row['pre']
        if starts and p['ready']:
            starts.pop(0)
        if selected is not None and p['rsp_ready']:
            del pending[selected]
            selected = None
        if p['req_valid'] and row['drive']['req_ready']:
            pending[p['req_id']] = 0 if p['req_write'] else word(p['req_addr'], seed)
    raise TimeoutError('DMA')


def word(addr, seed):
    return (seed ^ (addr * 0x9e3779b9)) & 0xffffffff


def validate_dma(trace, config, seed):
    from oracle import Dma
    n, rr, latency = config['N'], config['RR'], config['L']
    initial = {a+i: (word(a, seed) >> (8*i)) & 255 for a in range(0, 64*n, 4) for i in range(4)}
    model = Dma(initial, channels=n, latency=latency)
    pointer, held, started, requests = 0, None, [], []
    for row in trace[1:]:
        cycle, d, p, post = (row[k] for k in ('cycle', 'drive', 'pre', 'post'))
        known(cycle, p, 'ready', 'busy', 'done', 'req_valid', 'rsp_ready')
        ch, target = d['channel'], d['rsp_id']
        check(p['ready'] == (ch not in model.active), 'start-ready', cycle)
        possible = [(pointer+i) % n for i in range(n)]
        grant = next((i for i in possible if i in model.active and model.active[i].due is None), None)
        check(p['req_valid'] == (grant is not None), 'request-valid', cycle)
        rx = model.active.get(target)
        check(p['rsp_ready'] == bool(rx and rx.due is not None and cycle >= rx.due), 'response-ready', cycle)
        if p['req_valid']:
            known(cycle, p, 'req_id', 'req_write', 'req_addr', 'req_data')
            payload = tuple(p['req_' + key] for key in ('id', 'write', 'addr', 'data'))
            if held is not None:
                check(payload == held, 'stalled-request', cycle, payload, held)
            else:
                check(payload[0] == grant, 'priority', cycle, grant, payload[0])
            held = None if d['req_ready'] else payload
            if d['req_ready']:
                model.request(cycle, *payload)
                requests.append([cycle, *payload])
                pointer = (payload[0]+1) % n if rr else 0
        if p['rsp_ready'] and d['rsp_valid']:
            model.response(cycle, target, d['rsp_data'])
        if p['ready'] and d['start']:
            model.start(cycle, ch, d['src'], d['dst'], d['words'])
            started.append((ch, d['words']))
        finished = [i for i, job in model.active.items() if not job.words]
        check(post['done'] == sum(1 << i for i in finished), 'done', cycle)
        for i in finished:
            model.done(cycle, i)
        check(post['busy'] == sum(1 << i for i in model.active), 'busy', cycle)
    model.finish()
    check(started == [(i, 4) for i in reversed(range(n))] + [(0, 0)], 'descriptor-tail')
    for ch in range(n):
        for offset in range(ch*64, ch*64+16):
            check(model.bus.memory[4096+offset] == initial[offset], 'memory', offset)
    return dict(requests=requests, channels=n, cycles=len(trace))
