"""Port-level reference transitions and deterministic exhaustive stimulus."""

from itertools import product
from random import Random

SEED = 0xC06
LINK_IN = dict(rst=1, stall=1, flush=1, valid=1, payload=8, ready=1, cancel=1)
LINK_OUT = dict(up_ready=1, up_cancel=1, down_valid=1, data=8, replaced=1, dropped=1)
SLOT_OUT = dict(up_ready=1, down_valid=1, token=3, data=8, advance=1, fire=1,
                moving=1, occupied=1, replaced=1)
PORT_IN = dict(rst=1, local_reset=1, req_valid=1, req_token=3, req_data=8, grant_valid=1,
               grant_token=3, cancel=1, cmd_ready=1, rsp_valid=1, rsp_token=3,
               rsp_data=8, done_ready=1)
PORT_OUT = dict(req_ready=1, busy=1, token=3, consume=1, cmd_valid=1, cmd_data=8,
                rsp_ready=1, done_valid=1, done_data=8, drained=1, committed=1,
                immediate=1, resumed=1)


def link_vectors(pins, depth):
    random = Random(SEED)
    for flags in product(range(2), repeat=7):
        full, rst, stall, flush, valid, ready, cancel = flags
        yield {"rst": 1}
        if full:
            for i in range(max(depth, 1)):
                yield dict(valid=1, ready=1, payload=111 + i, tag=7)
        yield dict(rst=rst, stall=stall, flush=flush, valid=valid, ready=ready,
                   cancel=cancel, payload=99, tag=3)
        for _ in range(max(depth, 1)):
            yield dict(ready=1)
    for _ in range(1200):
        drive = {name: random.randrange(1 << width) for name, width in pins.items()}
        drive.update(rst=random.randrange(101) == 0, flush=random.randrange(43) == 0)
        yield drive
    for _ in range(max(depth, 1)):
        yield dict(ready=1)


def link_model(depth, collapse, hold):
    # Store payload even in empty slots to check the HOLD_PAYLOAD options.
    slots = [(False, 0)] * max(depth, 1)

    def step(rst, stall, flush, valid, payload, ready, cancel, update=True):
        full, data = slots[-1]
        clear = rst or flush
        updated = slots.copy()
        if depth:
            offer = full and not clear
            kill = False
            free = ready or cancel
            for i in reversed(range(depth)):
                present, word = slots[i]
                if clear:
                    updated[i] = False, word
                elif not stall and (free or not present):
                    push, new = slots[i - 1] if i else (valid, payload)
                    updated[i] = push, new if push else word
                elif free:
                    updated[i] = False, word
                free = not (clear or stall) and (free or not present)
            ack = free
        else:
            offer = full
            kill = cancel and not full
            ack = (ready or (collapse and not full)) and not (full and cancel)
            if ack:
                updated[0] = valid, payload if valid or not hold else data
            if cancel:
                updated[0] = False, updated[0][1]
        if update:
            slots[:] = [(False, 0)] * len(slots) if rst else updated
        return dict(up_ready=ack, up_cancel=kill, down_valid=offer, data=data,
                    replaced=offer and cancel and ack and valid and not kill,
                    dropped=offer and cancel and not ack)

    return step


def slot_model():
    queue = []
    token = data = 0

    def step(rst, stall, flush, valid, tag, payload, ready, cancel, update=True):
        nonlocal token, data
        active = not (rst or flush)
        full = bool(queue)
        offer = active and full and not (stall or cancel)
        fire = offer and ready
        moving = fire or (active and full and cancel)
        if update and (moving or not active):
            queue.clear()
        ack = active and not stall and (not full or moving)
        out = dict(up_ready=ack, down_valid=offer, token=token, data=data, advance=ack,
                   fire=fire, moving=moving, occupied=full, replaced=moving and cancel and ack and valid)
        if not update:
            return out
        if rst:
            token = data = 0
        elif ack and valid:
            token, data = tag, payload
            queue.append((tag, payload))
        return out

    return step


def port_vectors(spec):
    acquire = dict(req_valid=1, req_token=3, req_data=170)
    ticket = dict(grant_valid=1, grant_token=3)
    send = dict(ticket, cmd_ready=1)
    answer = dict(send, rsp_valid=1, rsp_token=3, rsp_data=99)
    prefixes = [[], [acquire], [acquire, ticket], [acquire, send], [acquire, answer]]
    if spec:
        prefixes.extend([[acquire, ticket, dict(cancel=1)], [acquire, send, dict(local_reset=1)]])
    # Every reachable phase, including a held command and a poisoned load.
    # Grant/response status is absent, mismatching, or matching.
    for prefix, grant, rsp in product(prefixes, range(3), range(3)):
        for rst, local_reset, cancel, cmd_ready, done_ready in product(range(2), repeat=5):
            yield dict(rst=1)
            yield from prefix
            yield dict(rst=rst, local_reset=local_reset, req_valid=1, req_token=6, req_data=26,
                       grant_valid=grant != 0, grant_token=3 if grant == 2 else 1, cancel=cancel,
                       cmd_ready=cmd_ready, rsp_valid=rsp != 0, rsp_token=3 if rsp == 2 else 1,
                       rsp_data=250, done_ready=done_ready)
    random = Random(SEED)
    for _ in range(1600):
        drive = {name: random.randrange(1 << width) for name, width in PORT_IN.items()}
        drive.update(rst=random.randrange(151) == 0, local_reset=random.randrange(61) == 0,
                     cancel=random.randrange(7) == 0)
        yield drive
    for i in range(8):
        yield dict(grant_valid=1, grant_token=i, cmd_ready=1, done_ready=1)
    for i in range(8):
        yield dict(rsp_valid=1, rsp_token=i, cmd_ready=1, done_ready=1)
    yield dict(done_ready=1)
    yield {}


def port_model(spec):
    token = word = result = 0
    history = []

    def step(rst, local_reset, req_valid, req_token, req_data, grant_valid, grant_token,
             cancel, cmd_ready, rsp_valid, rsp_token, rsp_data, done_ready, update=True):
        nonlocal token, word, result
        previous = history.copy()
        busy = bool(history)
        committed = "permit" in history
        stop = cancel or local_reset
        ack = not (rst or local_reset or busy)
        consume = (busy and not committed and not (rst or stop) and
                   grant_valid and grant_token == token)
        if consume:
            history.append("permit")
        if spec and stop and committed:
            history.append("kill")
        offer = not rst and "permit" in history and "sent" not in history
        if offer and cmd_ready:
            history.append("sent")
        listen = not rst and "sent" in history and "reply" not in history and rsp_token == token
        complete = not rst and "reply" in history and "kill" not in history
        drained = listen and rsp_valid and "kill" in history
        out = dict(req_ready=ack, busy=busy, token=token, consume=consume,
                   cmd_valid=offer, cmd_data=word, rsp_ready=listen, done_valid=complete,
                   done_data=result, drained=drained, committed=committed,
                   immediate=consume and listen and rsp_valid,
                   resumed=committed and offer and cmd_ready and cancel)
        if not update:
            history[:] = previous
        elif rst:
            history.clear()
            token = word = result = 0
        elif ack and req_valid:
            token, word = req_token, req_data
            history.append("acquire")
        elif (busy and stop and not committed) or drained or (
                "reply" in history and (done_ready or "kill" in history)):
            history.clear()
        elif listen and rsp_valid:
            history.append("reply")
            result = rsp_data
        return out

    return step


def lockstep_model():
    slots = [(0, 0)] * 3
    stalled = False

    def step(rst, stall, flush, valid, payload, watch, update=True):
        nonlocal stalled
        present, data = slots[-1]
        fire = present and not (rst or stall or flush)
        out = dict(down_valid=present, data=data, fire=fire, resumed=stalled and fire)
        if update:
            stalled = stall and present and not (rst or flush)
            if not stall:
                slots[:] = [(valid, payload)] + slots[:-1]
            if flush:
                slots[:] = [(0, word) for _, word in slots]
            if rst:
                slots[:] = [(0, 0)] * 3
        return out

    return step


def model(source, params):
    if source == "lockstep":
        pins = dict(rst=1, stall=1, flush=1, valid=1, payload=8, watch=1)
        out = dict(down_valid=1, data=8, fire=1, resumed=1)
        return pins, out, lockstep_model(), link_vectors(pins, 3)
    settings = dict(item.split("=") for item in params)
    if source == "effect":
        spec = settings["SPECULATIVE"] == "true"
        return PORT_IN, PORT_OUT, port_model(spec), port_vectors(spec)
    if source == "slot":
        pins = dict(LINK_IN, tag=3)
        return pins, SLOT_OUT, slot_model(), link_vectors(pins, 1)
    depth = int(settings["DEPTH"])
    transition = link_model(depth, settings.get("COLLAPSE") == "true", settings.get("HOLD") == "true")
    return LINK_IN, LINK_OUT, transition, link_vectors(LINK_IN, depth)
