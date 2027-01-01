"""Two traffic generators and a reordering AXI responder."""
from collections import defaultdict, deque
import json
import random

from test_monitor import Monitor, drive, fire, payload, read_beat, write_status
from test_sim import Sim


def check_mutations(trace, width, bits):
    """Reject the first corrupted edge, before the trace can diverge."""
    rows = [json.loads(line) for line in trace.read_text().splitlines()][5:]
    rows = [r["drive"] | r["sample"] for r in rows]
    cases = {}

    def mutate(name, pred, key, reason, **patch):
        index = next(i for i, p in enumerate(rows) if pred(i, p))
        monitor = Monitor(width, bits)
        for j, pins in enumerate(rows[:index]):
            monitor.sample(j, pins)
        damaged = rows[index].copy()
        for k, v in patch.items():
            damaged[k] = v(damaged[k]) if callable(v) else v
        try:
            monitor.sample(index, damaged)
        except AssertionError as exc:
            assert exc.args[0][:3] == (index, key, reason), exc
            cases[name] = exc.args[0]
        else:
            raise AssertionError(f"missed {name} at {index}")

    mutate("early last", lambda i, p: p["mem_rvalid"] and not p["mem_rlast"],
           "mem_r", "LAST", mem_rlast=1)
    mutate("wrong id", lambda i, p: p["mem_rvalid"], "mem_r",
           "unexpected ID or duplicate", mem_rid=0)
    mutate("wrong route", lambda i, p: p["mem_arvalid"] and p["mem_arready"],
           "mem_ar", "route", mem_arid=lambda i: i ^ (1 << bits))
    mutate("excess credit", lambda i, p: p["a_arvalid"] and not p["a_arready"]
           and sum(fire(x, "a", "ar") for x in rows[:i]) == 2,
           "a_ar", "credit", a_arready=1)
    mutate("unstable", lambda i, p: i and rows[i-1]["mem_wvalid"] and not rows[i-1]["mem_wready"],
           "mem_w", "stall", mem_wdata=lambda d: d ^ 1)
    mutate("bad status", lambda i, p: p["mem_bvalid"], "mem_b", "order/data/status",
           mem_bresp=lambda r: r ^ 2)
    mutate("same id reordered", lambda i, p: p["mem_rvalid"], "mem_r", "order/data/status",
           mem_rdata=lambda d: (d + 0x400 * 0x9E3779B1) % (1 << width))
    final = next(x for x in reversed(rows) if x["mem_bvalid"])
    mutate("duplicate", lambda i, p: i == len(rows)-1, "mem_b", "unexpected ID or duplicate",
           mem_bvalid=1, mem_bid=final["mem_bid"], mem_bresp=final["mem_bresp"])
    (trace.parent / "violations.json").write_text(json.dumps(cases, indent=2))
    print("Detected", ", ".join(cases))


def pair_test(path, width, bits, seed):
    sim = Sim(path, "AxiPair", "interconnect/fabric.syl", A=width, W=width, I=bits)
    rng = random.Random(seed)
    size = 2 if width == 32 else 3
    # Reset discards accepted requests and held data, including parked R/B.
    sim.tick(a_arvalid=1, a_awvalid=1, a_wvalid=1, a_wlast=1)
    sim.tick(mem_arready=1, mem_awready=1, mem_wready=1)
    sim.tick(mem_rvalid=1, mem_rlast=1, mem_bvalid=1)
    reset = sim.tick(rst=1)
    assert not any(v for k, v in reset.items() if k.endswith(("ready", "valid")))
    monitor = Monitor(width, bits)
    streams = defaultdict(deque)
    replies = {"r": defaultdict(deque), "b": defaultdict(deque)}
    aw, w = deque(), deque()
    held = {}
    for p in ("a", "b"):
        for i in range(24):
            addr = (1 << (width - 1)) + (p == "b") * 0x10000 + i * 1024
            token = 1 if i < 2 else rng.randrange(1 << bits)
            length = 1 if not i else rng.randrange(6)
            for c in ("aw", "ar"):
                streams[p, c].append((token, addr, length, size, 1))
            for j in range(length + 1):
                streams[p, "w"].append((rng.getrandbits(width), rng.getrandbits(width//8),
                                         int(j == length)))
    servicing = None
    first = {"r": True, "b": True}
    accepted = defaultdict(list)
    r_done = []
    for cycle in range(6000):
        pins = {}
        for (p, c), q in streams.items():
            if q and (cycle < 25 or rng.randrange(4)):
                held[p, c] = q[0]
        for c in ("aw", "ar", "w"):
            pins["mem_" + c + "ready"] = int((cycle >= 10 if c == "aw" else True)
                                              and bool(rng.randrange(4)))
        if cycle < 10:
            pins["mem_arready"] = 1
            pins["mem_wready"] = int(cycle > 3)
        for c in ("r", "b"):
            for p in ("a", "b"):
                pins[p + "_" + c + "ready"] = int((cycle > 60 or (c == "r" and cycle < 20)) and rng.randrange(3) != 0)
            options = [k for k, q in replies[c].items() if q]
            if not options or ("mem", c) in held:
                continue
            if first[c]:
                if len(accepted[c]) < 4:
                    continue
                assert accepted[c][0][0] == 1
                assert accepted[c][1][0] == (1 << bits) + 1
                assert max(x[1] for x in accepted[c]) < cycle
                token = accepted[c][1][0]
                first[c] = False
                if c == "r":
                    servicing = token
            elif c == "r" and servicing is not None:
                token = servicing
            else:
                token = rng.choice(options)
            held["mem", c] = replies[c][token][0]
        for (p, c), packet in held.items():
            drive(pins, p, c, packet)
        sample = sim.tick(**pins)
        monitor.sample(cycle, sample)
        if fire(sample, "mem", "r") and sample["mem_rlast"]:
            r_done.append(sample["mem_rid"])
        for p, c in list(held):
            if fire(sample, p, c):
                packet = held.pop((p, c))
                if p == "mem":
                    replies[c][packet[0]].popleft()
                    if c == "r" and packet[-1]:
                        servicing = None
                else:
                    streams[p, c].popleft()
        if fire(sample, "mem", "ar"):
            token, addr, length, _, _ = payload(sample, "mem", "ar")
            accepted["r"].append((token, cycle))
            for j in range(length + 1):
                replies["r"][token].append((token, *read_beat(addr, j, size, j == length, width)))
        if fire(sample, "mem", "aw"):
            aw.append(payload(sample, "mem", "aw"))
        if fire(sample, "mem", "w"):
            w.append(sample["mem_wlast"])
        while aw and len(w) > aw[0][2]:
            token, addr, length, _, _ = aw.popleft()
            for j in range(length + 1):
                assert w.popleft() == int(j == length)
            replies["b"][token].append((token, write_status(addr)))
            accepted["b"].append((token, cycle))
        if not any(streams.values()) and monitor.drained():
            break
    else:
        raise AssertionError("traffic did not drain")
    for c in ("r", "b"):
        first_reply = next(r for r in monitor.routes if r[1] == c)
        assert first_reply[2] == (1 << bits) + 1
        assert len(accepted[c]) == 48
        print(c, "accepted (id, edge)", accepted[c][:4], "then first response", first_reply)
    assert r_done[0] == (1 << bits) + 1
    assert list(monitor.high.values()) == [2]*4
    assert {"r", "b", "aw-first", "w-first"} <= monitor.orders
    for _ in range(8):
        monitor.sample(cycle+1, sim.tick())
    assert monitor.drained()
    sim.finish()
    check_mutations(sim.path / "trace.jsonl", width, bits)
