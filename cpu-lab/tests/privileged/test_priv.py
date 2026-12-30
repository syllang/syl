#!/usr/bin/env python3
"""Run actual emitted RTL against a transaction-level architectural model."""
import argparse
import os
from pathlib import Path
import random
import subprocess
import tempfile

from test_model import Model

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
SRC = LAB / 'cores/privileged'
OUTPUTS = ('sys_ok sys_data redirect target trap interrupt reason badaddr mode dmode status '
           'satp fence fence_va fence_asid pmpcfg pmpaddr frm ext_event allow').split()


def vectors(xlen, seed, ext, sweep):
    rng = random.Random(seed)
    mask = (1 << xlen)-1
    reset = [1] + [0]*19
    cycle = 0

    def step(i=0, src=0, fault=None, irq=0, boundary=False, retired=0, fp=None, check=None):
        nonlocal cycle
        cycle += 1
        if check is None:
            check = (rng.choice((0, 1, 3)), rng.randint(0, 8192), rng.randrange(8), rng.randint(1, 7))
        return [0, cycle*2, i, src & mask, rng.getrandbits(xlen), int(i != 0), int(fault is not None),
                fault or 0, rng.getrandbits(xlen), retired, int(boundary), irq, cycle*3, 7, fp or 0,
                int(fp is not None), *check]

    def csr(a, value=None, op=None, rs=None, **kwargs):
        op = op or (2 if value is None else 1)
        if rs is None:
            rs = int(value is not None)
        return step((a << 20) | (rs << 15) | (op << 12) | 0xf3, value or 0, **kwargs)

    def enter(level, extra=0):
        yield csr(0x300, (level << 11) | extra)
        yield csr(0x341, 0xabcdef)
        yield step(0x30200073)

    if sweep:
        # Probe every CSR encoding under the reset policy. Reset between
        # probes so a write to medeleg, MPP or a PMP lock cannot leak.
        for level in (3, 1, 0):
            for a in range(4096):
                for value in (None, mask):
                    yield reset
                    if level != 3:
                        if level:
                            yield csr(0x300, level << 11)
                        yield step(0x30200073)
                    yield csr(a, value)
        return

    # A locked TOR entry also owns the address in another cfg bank.
    yield reset
    yield csr(0x3b7, 0x123)
    yield csr(0x3b8, 0x190)
    yield csr(0x3a2, 0x89)
    yield csr(0x3b7, 0x100)
    yield csr(0x3b7)
    yield reset
    yield csr(0x320, 5)
    for a in (0xb00, 0xb02, 0xb80, 0xb82):
        yield csr(a, 0xaabbccdd)
    yield csr(0x320, 0)
    for n in range(4):
        yield step(retired=n)
        for a in (0xb00, 0xb02, 0xc00, 0xc01, 0xc02, 0xc80, 0xc81, 0xc82):
            yield csr(a)
    for level in (0, 1, 3):
        for gate in (0, 3, 7):
            for a in (0x100, 0x104, 0x180, 0x300, 0x301, 0x302, 0x303, 0x344, 0x310,
                      0x3a1, 0x3b0, 0x5c0, 0x7c0, 0xf14, 0xc00, 0xc01, 0xc02, 0xfff):
                for op in (1, 2):
                    yield reset
                    yield csr(0x306, gate)
                    yield csr(0x106, 7-gate if gate else 7)
                    yield csr(0x7c0, gate)
                    yield from enter(level)
                    yield csr(a, 0x123 if op == 1 else None)
                    yield step()
    for i in (0x10200073, 0x30200073, 0x10500073, 0x12310073, 0x100073, 0x73, 0x40200073):
        for level in (3, 1, 0):
            for flags in (0, 0x720000):
                yield reset
                yield from enter(level, flags)
                yield step(i, 0x1234)
                yield step()
    for level in (3, 1, 0):
        for delegated in (0, mask):
            for cause in (*range(10), 11, 12, 13, 15):
                yield reset
                yield csr(0x302, delegated)
                yield csr(0x305, 0x201)
                yield csr(0x105, 0x401)
                yield from enter(level, 0x2a)
                yield step(fault=cause)
                for offset in (0, 65, 66, 67):
                    yield csr((0x100 if level < 3 and delegated and cause != 11 else 0x300) + offset)
                yield step(0x10200073 if level < 3 and delegated and cause != 11 else 0x30200073)
                yield step()
    for level in (3, 1, 0):
        for delegated in (0, 0x222, 0x20, 0x202):
            for pattern in range(64):
                pending = sum(1 << b for j, b in enumerate((11, 9, 7, 5, 3, 1)) if pattern >> j & 1)
                yield reset
                yield csr(0x303, delegated)
                yield csr(0x304, -1)
                yield csr(0x305, 0x101)
                yield csr(0x105, 0x201)
                yield from enter(level, rng.choice((0, 2, 128, 130)))
                yield step(irq=pending)
                yield csr(0x5c0, 7, boundary=True, irq=pending, fault=13)
                yield step()
    yield reset
    for a in (0x344, 0x144, 0x104, 0x344, 0x304):
        yield csr(0x303, 0x222)
        yield csr(a, 0x22, op=2, irq=0x200)
        yield csr(a)
    for a in (1, 2, 3):
        yield csr(a)
        yield csr(0x300, 1 << 13)
        yield csr(a, 0xf6)
        yield step(fp=9)
        yield csr(3)
        yield csr(0x300, 0)
    for level, grant in ((3, 0), (1, 1), (1, 0), (0, 1)):
        yield reset
        yield csr(0x7c0, grant)
        yield from enter(level)
        yield csr(0x5c0, 1)
        yield csr(0x5c0)
        yield csr(0x5c0, 1, fault=1)
        yield csr(0x5c0)
    for _ in range(20):
        yield reset
        for j in range(16):
            yield csr(0x3b0+j, (j+1)*64 + rng.randrange(16))
        for bank in range(0, 4, xlen//32):
            yield csr(0x3a0+bank, rng.getrandbits(xlen))
        for j in range(16):
            yield csr(0x3b0+j, rng.randrange(2048))
            yield csr(0x3b0+j)
        for bank in range(0, 4, xlen//32):
            yield csr(0x3a0+bank)
            yield csr(0x3a0+bank, rng.getrandbits(xlen))
        for _ in range(120):
            yield step()
    for cfg in (0x09, 0x13, 0x18, 0x1f, 0x8d, 0x97, 0x99, 0x9f):
        yield reset
        yield csr(0x3b0, 4)
        yield csr(0x3b1, 9)
        yield csr(0x3b2, -1)
        yield csr(0x3a0, (31 << 16) | (cfg << 8))
        for address in (15, 16, 31, 32, 35, 36, 39, 40, 47, 48, 1 << 55, (1 << 56)-1):
            for level in (0, 1, 3):
                for size in (0, 3, 6):
                    yield step(check=(level, address, size, rng.randint(1, 7)))
        yield csr(0x3b0, 0)
        yield csr(0x3b1, 0)
    for _ in range(16):
        yield reset
        for _ in range(180):
            a = rng.choice((0x300, 0x100, 0x180, 0x305, 0x105, 0x340, 0x140, 0x341, 0x141,
                            0x342, 0x142, 0x343, 0x143, 0x302, 0x303, 0x304, 0x344, 0x104,
                            0x144, 0x5c0, 0x7c0, 0x306, 0x106, 0x320, 1, 2, 3))
            rs = rng.randrange(32)
            yield csr(a, rng.getrandbits(xlen) if rs else 0, op=rng.choice((1, 2, 3, 5, 6, 7)), rs=rs)
            yield csr(a)


def compile_rtl(tmp, xlen, ext):
    def emit(top, file, *params):
        subprocess.run([os.getenv('SYLC', 'sylc'), '--package-root', LAB, '--top', top,
                        *[arg for p in params for arg in ('--param', p)],
                        SRC/file, '--out', tmp/f'{top}.sv'], cwd=tmp, check=True)
    emit('Priv', 'priv.syl', f'X={xlen}', 'F=true', 'D=true', f'EXT={str(ext).lower()}')
    emit('Pmp', 'pmp.syl')
    subprocess.run(['iverilog', '-g2012', '-s', 'test_ports', f'-DXLEN={xlen}', '-o', 'test',
                    'Priv.sv', 'Pmp.sv', HERE/'test_ports.sv'], check=True, cwd=tmp)


def run(tmp, xlen, seed, ext, sweep=False):
    compile_rtl(tmp, xlen, ext)
    expected = []
    with (tmp/'test_vectors.txt').open('w') as f:
        for n, tx in enumerate(vectors(xlen, seed, ext, sweep)):
            print(*(f'{v:x}' for v in tx), file=f)
            if tx[0]:
                model = Model(xlen, ext)
            else:
                expected.append((n, tx, model.step(*tx[1:])))
    result = subprocess.run(['vvp', 'test'], cwd=tmp, check=True, capture_output=True, text=True)
    for (n, tx, want), line in zip(expected, result.stdout.splitlines(), strict=True):
        got = dict(zip(OUTPUTS, line.split(), strict=True))
        for key, value in want.items():
            if int(got[key], 16) != value:
                raise AssertionError(f'RV{xlen} vector {n}: {key}={got[key]} expected={value:x}, tx={tx}')
    print(f'RV{xlen} EXT={ext} seed={seed} verified {len(expected)} transactions')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--seed', type=int, default=1977)
    parser.add_argument('--sweep', action='store_true', help='sweep the complete CSR address space')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        for xl, enable in ((64, True), (32, True), (64, False)):
            run(Path(directory), xl, args.seed, enable, args.sweep)
