#!/usr/bin/env python3
"""Full V1 + Priv + PMP + MMU + atomic + optional FP versus QEMU virt."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
import sys
import shutil

HERE = Path(__file__).resolve().parent
LAB = Path(os.getenv('CPU_LAB', HERE.parents[1])).resolve()


def run(*command, **kwargs):
    return subprocess.run(command, check=True, timeout=30, **kwargs)


def qemu(tmp, fp):
    # This specific program has no self-edges before the shutdown store.
    # TCG sometimes logs the same pre-instruction snapshot on TB re-entry.
    # Reject that whole reference run before starting any RTL comparison.
    for attempt in range(5):
        snapshots, traps = capture(tmp, fp)
        duplicate = next((i for i in range(1, len(snapshots))
                          if snapshots[i] == snapshots[i-1]
                          and i not in {t[3] for t in traps}), None)
        if duplicate is None:
            return snapshots, [(pc, cause, addr, snapshots[n][0])
                               for pc, cause, addr, n in traps]
        log = Path(tempfile.mkdtemp(prefix='test_qemu_rejected_'))/'trace.log'
        shutil.copyfile(tmp/'test_qemu.log', log)
        print(f'rejected QEMU run {attempt+1}, repeated state at event {duplicate}, '
              f'pc={snapshots[duplicate][0]:#x}, saved {log}', file=sys.stderr)
    raise AssertionError('five unusable QEMU traces')


def capture(tmp, fp):
    run('clang', '--target=riscv64', '-fuse-ld=lld', '-march=rv64imafd_zicsr_zifencei',
        '-mabi=lp64', '-nostdlib', '-Wl,-Ttext=0x80000000,--oformat=binary',
        '-DFP' if fp else '-UFP', '-o', 'test.bin', HERE/'test_stream.S', cwd=tmp)
    image = (tmp/'test.bin').read_bytes()
    (tmp/'test_image.hex').write_text(image.ljust(65536, b'\0').hex(' '))
    cpu = 'rv64,c=false,sv48=false,sv57=false,sstc=false,svade=true'
    if not fp:
        cpu += ',f=false,d=false,zfa=false'
    run('qemu-system-riscv64', '-cpu', cpu, '-machine', 'virt', '-m', '64M',
        '-accel', 'tcg,one-insn-per-tb=on', '-icount', 'shift=2,align=off,sleep=off', '-display', 'none', '-serial', 'none',
        '-monitor', 'none', '-nodefaults', '-no-reboot', '-bios', 'test.bin',
        '-d', 'cpu,int,nochain', '-D', 'test_qemu.log', cwd=tmp)
    snapshots = []
    traps = []
    for block in (tmp/'test_qemu.log').read_text().split(' priv ')[1:]:
        pc = int(re.search(r'\bpc\s+(\w+)', block)[1], 16)
        if pc < 0x80000000:
            continue
        mode = {'M': 3, 'S': 1, 'U': 0}[block.strip()[0]]
        state = int(re.search(r'\bmstatus\s+(\w+)', block)[1], 16)
        regs = [int(v, 16) for v in re.findall(r'\bx\d+/\w+\s+(\w+)', block)]
        offset = pc - 0x80000000
        insn = int.from_bytes(image[offset:offset+4], 'little')
        snapshots.append((pc, mode, state, insn, regs))
        # virt may execute the idle loop before its shutdown takes effect.
        if insn == 0x0062a023 and regs[5:7] == [0x100000, 0x5555]:
            break
        for row in re.findall(r'async:(\d), cause:(\w+), epc:(\w+), tval:(\w+)', block):
            irq, cause, epc, badaddr = (int(f, 16) for f in row)
            traps.append((epc, cause | irq << 63, badaddr, len(snapshots)))
    assert traps and len(snapshots) > 100
    return snapshots, traps


def simulate(tmp, cache, fp, ext=False):
    args = []
    for name, value in [('CACHE', cache), ('F', fp), ('D', fp), ('EXT', ext)]:
        args.extend(['--param', f'{name}={str(value).lower()}'])
    run(os.getenv('SYLC', 'sylc'), '--package-root', LAB, '--top', 'SystemCore', *args,
        LAB/'cores/privileged/system.syl', '--out', 'test_core.sv', cwd=tmp)
    run('iverilog', '-g2012', '-s', 'test_system', '-o', 'test', 'test_core.sv',
        HERE/'test_system.sv', cwd=tmp)
    lines = run('vvp', 'test', cwd=tmp, text=True, stdout=subprocess.PIPE).stdout.splitlines()
    return [tuple(int(v, 16) for v in row.split()[1:]) for row in lines if row.startswith('event ')]


def check(rows, snapshots, traps):
    observed = [(pc, cause, addr, dest)
                for pc, _, _, _, _, _, trap, _, cause, addr, dest in rows if trap]
    if observed != traps:
        raise AssertionError(f'trap mismatch\nRTL {observed}\nQEMU {traps}')
    stream = [row for row in rows if not row[7]]
    regs = snapshots[0][4].copy()
    for i, (got, want) in enumerate(zip(stream, snapshots, strict=True)):
        if got[:4] != want[:4] or regs != want[4]:
            diff = {j: (hex(a), hex(b)) for j, (a, b) in enumerate(zip(regs, want[4])) if a != b}
            raise AssertionError(f'event {i} RTL {list(map(hex, got[:4]))} '
                                 f'QEMU {list(map(hex, want[:4]))} GPR {diff}')
        if got[4]:
            regs[got[4]] = got[5]
    print(f'QEMU matched {len(stream)} instructions, {len(observed)} traps')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        for fp in (False, True):
            trace = qemu(tmp, fp)
            for cache in (False, True):
                print(f'CACHE={cache} F=D={fp}')
                check(simulate(tmp, cache, fp), *trace)
