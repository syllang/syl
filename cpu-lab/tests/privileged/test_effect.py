#!/usr/bin/env python3
"""Exercise the standalone message CSR under physical port waits and retries."""
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = Path(os.getenv("CPU_LAB", HERE.parents[1])).resolve()


def check(trace):
    # The bench prints policy immediately before retirement on the same edge.
    # Match by PC and instruction so duplicate or shifted pulses fail, even
    # for consecutive sends with identical payloads.
    pending = None
    sends = []
    reads = []
    traps = []
    for line in trace.splitlines():
        kind, *fields = line.split() or ['']
        if kind == 'policy':
            assert pending is None, (pending, line)
            pending = tuple(int(field, 16) for field in fields)
        if kind != 'event':
            continue
        pc, mode, _, insn, rd, data, trap, irq, reason, badaddr, _ = (
            int(field, 16) for field in fields)
        assert not irq, line
        if trap:
            assert badaddr == insn, line
            traps.append((mode, reason, insn >> 20))
        if not trap and insn & 0x7f == 0x73 and insn >> 20 == 0x7c1:
            assert mode == 3 and pending is not None, line
            addr, raw, accepted, valid, payload, flush, fault = pending
            assert (addr, raw, accepted, flush, fault) == (pc, insn, 1, 0, 0), pending
            sends.append(payload if valid else None)
            if rd:
                reads.append((rd, data))
            pending = None
        else:
            assert pending is None, (pending, line)
    assert pending is None, pending
    assert sends == [5, 7, 6, None, None, 6, 0, None, 9, None], sends
    assert reads == list(enumerate([0, 5, 7, 6, 6, 6, 0, 9], start=10)), reads
    assert traps == [(3, 2, 0x7c2), (0, 2, 0x7c1)], traps


def exercise(project, cache):
    cmd = [sys.executable, '-B', HERE/'test_install.py', '--lab', project,
           '--out', project/f'build-{cache}', '--firmware', HERE/'example/test_effect.S']
    if cache:
        cmd.append('--cache')
    result = subprocess.run(cmd, check=True, text=True, stdout=subprocess.PIPE)
    check(result.stdout)
    print(f'message CSR CACHE={cache} PASS')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        project = Path(directory)
        for name in ('cores', 'packages'):
            (project/name).symlink_to(LAB/name, target_is_directory=True)
        (project/'extensions').mkdir()
        (project/'extensions/fx.syl').symlink_to(LAB/'extensions/fx.syl')
        shutil.copyfile(HERE/'example/test_effect.syl', project/'extensions/policy.syl')
        for cached in (False, True):
            exercise(project, cached)
