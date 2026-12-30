#!/usr/bin/env python3
"""Run either target with an identical, pinned physical image layout."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess

HERE = Path(__file__).resolve().parent
SOC = HERE.parents[1] / 'soc/linux'
IMAGES = {'firmware.bin': 0x80000000, 'Image': 0x80200000,
          'board.dtb': 0x81e00000, 'rootfs.cpio': 0x82000000}


def reference():
    pages = [0] * 8192
    x = 0x91b5cad3
    expected = []
    for i in range(8):
        for j, prev in enumerate(pages):
            x = ((x ^ prev ^ j) * 16777619) & 0xffffffff
            pages[j] = x
        expected.append(f'SYL round {i} {x:08x}')
    return expected + ['SYL pid=1 status=0']


def verify(serial, events, target):
    lines = serial.splitlines()
    if [s for s in lines if s.startswith('SYL ')] != reference():
        raise ValueError('user output or sequence differs')
    if ('Linux version 6.6.30 ' not in serial or 'Kernel panic' in serial
            or not lines[-1].endswith('reboot: Power down')):
        raise ValueError('kernel did not boot and power down cleanly')
    pattern = (r'async:(\d), cause:([0-9a-f]+), epc:0x([0-9a-f]+)' if target == 'qemu'
               else r'trap async=(\d) cause=([0-9a-f]+) pc=([0-9a-f]+)')
    traps = [(int(a), int(c, 16), int(pc, 16)) for a, c, pc in re.findall(pattern, events)]
    # Interrupt count depends on implementation and WFI latency.
    for required in [(1, 7), (1, 5), (0, 9), (0, 12), (0, 13), (0, 15)]:
        if not any((a, c) == required for a, c, _ in traps):
            raise ValueError(f'missing trap {required}')
    calls = [pc for a, c, pc in traps if (a, c) == (0, 8)]
    if len(calls) != 19 or calls[1:17] != calls[1:3] * 8 or len(set(calls)) != 5:
        raise ValueError('wrong PID 1 ecall sequence')
    result = {'traps': len(traps), 'user_ecalls': calls}
    if target == 'syl':
        for mode in (3, 1, 0):
            if f'retire mode={mode} ' not in events:
                raise ValueError(f'missing retire in privilege {mode}')
        if len(re.findall(r'trap async=0 cause=8 pc=[0-9a-f]+ mode=0 .* satp=8', events)) != 19:
            raise ValueError('expected Sv39 U-mode calls')
        if ' err=1' in events:
            raise ValueError('physical bus fault')
        for cause in (4, 6):
            if not any(a == 0 and c == cause for a, c, _ in traps):
                raise ValueError('missing unaligned access trap')
        summary = re.fullmatch(r'(\d+) cycles retired=(\d+) traps=(\d+) pc=[0-9a-f]+ shutdown=5555',
                               events.splitlines()[-1])
        if not summary or int(summary[3]) != len(traps):
            raise ValueError('incomplete event trace or no shutdown')
        result.update(cycles=int(summary[1]), retired=int(summary[2]))
    return result


def run():
    parser = argparse.ArgumentParser()
    parser.add_argument('images', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--syl', type=Path, help='path to VSystemCore, default QEMU reference')
    parser.add_argument('--cycles', type=int, default=1000000000)
    args = parser.parse_args()
    root = args.images.resolve()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    target = 'syl' if args.syl else 'qemu'
    manifest = {'target': target, 'passed': False}
    try:
        for row in (SOC / 'SHA256SUMS').read_text().splitlines():
            digest, name = row.split()
            if hashlib.sha256((root / name).read_bytes()).hexdigest() != digest:
                raise ValueError(f'image mismatch for {name}')
        manifest['images'] = (SOC / 'SHA256SUMS').read_text().splitlines()
        events = out / 'events.log'
        if args.syl:
            cmd = [str(args.syl.resolve()), str(root), str(args.cycles)]
            manifest['rtl_executable_sha256'] = hashlib.sha256(args.syl.read_bytes()).hexdigest()
        else:
            cmd = ['qemu-system-riscv64', '-machine', 'virt', '-m', '64M', '-smp', '1',
                   '-cpu', 'rv64,c=false,f=false,d=false,zfa=false,sv48=false,sv57=false,sstc=false,svade=true',
                   '-icount', 'shift=2,align=off,sleep=off', '-display', 'none',
                   '-serial', 'stdio', '-monitor', 'none', '-nodefaults', '-no-reboot',
                   '-bios', str(root / 'firmware.bin'), '-d', 'int', '-D', str(events)]
            manifest['version'] = subprocess.check_output([cmd[0], '--version'], text=True).splitlines()[0]
            for name, addr in list(IMAGES.items())[1:]:
                path = str(root / name).replace(',', ',,')
                cmd += ['-device', f'loader,file={path},addr={addr:#x},force-raw=on']
        manifest['command'] = cmd
        with (out / 'serial.log').open('wb') as uart, (out / 'stderr.log').open('wb') as err:
            result = subprocess.run(cmd, cwd=out, stdout=uart, stderr=err,
                                    timeout=None if args.syl else 60)
        manifest['returncode'] = result.returncode
        result.check_returncode()
        manifest.update(verify((out / 'serial.log').read_text(), events.read_text(), target))
        manifest['passed'] = True
    finally:
        (out / 'status.json').write_text(json.dumps(manifest, indent=2) + '\n')
    print(f'{target} Linux boot passed ({out})')


if __name__ == '__main__':
    run()
