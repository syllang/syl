"""Compare combinational hazards and real issue/return edges independently."""
import argparse
from itertools import product
import json
from pathlib import Path
import subprocess

from v0_test import LAB, Sim, addi, reg


def cases(forward):
    # Include both orders of an address mismatch as well as both matching.
    for src, a, b in product((0, 1, 7, 31), repeat=3):
        for va, vb, ca, cb in product(range(2), repeat=4):
            candidates = [(0, va, a, ca), (1, vb, b, cb)]
            live = [c for c in candidates if c[1] and src and c[2] == src]
            owner = live[-1] if live else None
            a_hit = owner is not None and owner[0] == 0
            b_hit = owner is not None and owner[0] == 1
            wait = owner is not None and not (forward and owner[3])
            yield dict(drive=dict(src=src, va=va, vb=vb, rd_a=a, rd_b=b,
                                  complete_a=ca, complete_b=cb),
                       expect=dict(hit_a=int(a_hit), hit_b=int(b_hit), blocked=int(wait)))


def old_words():
    for src, dest, wr in product(range(32), range(32), range(2)):
        words = [0] + [0x80000000 + i for i in range(1, 32)]
        original = words[src]
        value = 0x70000000 + dest
        if wr and dest:
            words[dest] = value
        yield dict(drive=dict(src=src, address=dest, wr=wr, original=original, value=value),
                   expect=dict(collision=int(original != words[src]), resolved=words[src]))


def advance(sim):
    sim.cycle(rst=1)
    first = addi(7, 0, 5)
    second = reg(0x02000033, 7, 0, 0)
    consumer = addi(8, 7, 3)
    o = sim.cycle(v0=1, insn0=first, v1=1, insn1=second)
    assert o['waw'] and o['take0'] and not o['take1']
    o = sim.cycle(v0=1, insn0=second, wb_ready=0)
    assert o['mul_issue']
    for _ in range(2):
        o = sim.cycle(v0=1, insn0=consumer, freeze=1)
        assert not (o['retire'] or o['take0'] or o['mul_done'])
    o = sim.cycle(v0=1, insn0=consumer)
    assert o['retire'] and o['data'] == 5 and o['raw'] and not o['take0']
    o = sim.cycle(v0=1, insn0=consumer)
    assert not o['take0'] and not o['mul_done']
    o = sim.cycle(v0=1, insn0=consumer)
    assert o['mul_done'] and o['retire'] and o['take0'] and o['bypassed']
    assert sim.cycle()['data'] == 3

    # Arithmetic and independent-return domains can compete for the sole
    # write port. Block WB across the return, then release in age order.
    cfu = reg(0x200b, 9, 8, 0)
    o = sim.cycle(v0=1, insn0=cfu, v1=1, insn1=addi(10, 0, 42))
    assert o['take0'] and o['take1']
    assert sim.cycle(respond0=0)['cmd_valid0']
    for _ in range(4):
        o = sim.cycle(respond0=0)
        assert not o['retire'] and not o['cmd_valid0']
    o = sim.cycle(freeze=1, wb_ready=0)
    assert o['conflict'] and not o['retire']
    o = sim.cycle(wb_ready=0)
    assert o['conflict'] and not o['retire']
    for rd, data in ((9, 4), (10, 42)):
        o = sim.cycle()
        assert o['retire'] and (o['rd'], o['data']) == (rd, data)
    assert not sim.cycle()['retire']


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sylc', default='sylc')
    parser.add_argument('--bindings-root', type=Path, default=LAB/'manual')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    for top, param, trace in (
        ('Producer', 'BYPASS=true', cases(True)),
        ('Producer', 'BYPASS=false', cases(False)),
        ('ReadOld', 'W=32', old_words()),
    ):
        path = args.out.resolve()/(param+'.json')
        stimuli = list(trace)
        path.write_text(json.dumps(stimuli))
        subprocess.run([args.sylc, 'sim', 'cores/inorder/hazard.syl', '--top', top,
                        '--param', param, '--stimulus', path, '--fail-on-x'],
                       cwd=LAB, check=True)
        print(top, param, len(stimuli), 'passed')
    args.top = 'V0'
    sim = Sim(args, dict(LATENCY=3, RF=0), 'ordered')
    try:
        advance(sim)
        print('ordered RAW, WAW and delayed response passed')
    finally:
        sim.close()


if __name__ == '__main__':
    main()
