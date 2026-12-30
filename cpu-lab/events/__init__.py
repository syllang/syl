"""Versioned rising-edge observations and architectural differential checking."""

import json
from pathlib import Path

SCHEMA = "syl.cpu.events/1"
SAMPLING = "posedge:pre-handshake,post-state"


def header(*, design, image, seed, model, config, tool):
    return dict(schema=SCHEMA, sampling=SAMPLING, design=design, image=image,
                seed=seed, model=model, config=config, tool=tool)


def frame(cycle, *, inputs=None, debug=(), arch=(), bus=(), wait=None, state=None):
    return dict(cycle=cycle, inputs={} if inputs is None else inputs,
                debug=list(debug), arch=list(arch), bus=list(bus), wait=wait,
                state={} if state is None else state)


def commit(hart, order, token, pc, insn, next_pc, *, gpr=None, csr=(), trap=None, store=None):
    return dict(hart=hart, order=order, token=token, pc=pc, insn=insn, next_pc=next_pc,
                kind="trap" if trap is not None else "retire", gpr=gpr, csr=list(csr),
                trap=trap, store=store)


def debug(slot, token, stage, *, parent=None, reason=None, transaction=None):
    return dict(slot=slot, token=token, stage=stage, parent=parent,
                reason=reason, transaction=transaction)


def bus(hart, logical_store_id, byte_addr, mask, data):
    return dict(hart=hart, logical_store_id=logical_store_id, byte_addr=byte_addr,
                mask=mask, data=data)


def fire(valid, ready):
    """Sample settled one-bit controls before the edge. Never coerce X or Z."""
    if any(type(bit) not in (int, bool) or bit not in (0, 1) for bit in (valid, ready)):
        raise ValueError("invalid or unknown handshake control")
    return bool(valid and ready)


def write(path, header, frames, *, drained=True):
    with Path(path).open("x", encoding="utf8") as stream:
        def emit(row):
            print(json.dumps(row, separators=(",", ":"), allow_nan=False), file=stream)
        emit(header)
        count = 0
        for count, row in enumerate(frames, 1):
            emit(row)
        emit(dict(end=count, drained=drained))


from .check import compare, replay
