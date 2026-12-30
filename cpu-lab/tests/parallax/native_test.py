"""Replay identical pre-edge inputs and check bus offers and retirement."""

import json
import subprocess


def replay(lab, work, depths, name):
    stimulus = [{'drive': {'rst': 1}, 'clocks': ['clk']}] * 2
    inputs = 'i_ready i_rsp_valid i_rsp_data i_rsp_error d_ready d_rsp_valid d_rsp_data d_rsp_error'
    outputs = 'i_valid i_addr d_valid d_addr d_write d_wdata d_mask retire_valid halted'
    for line in (work / f'{name}.txt').read_text().splitlines():
        kind, *row = line.split()
        if kind == 'BUS':
            drive = dict(zip(inputs.split(), (int(x, 16) for x in row[:8]), strict=True))
            drive['rst'] = 0
            raw = dict(zip(outputs.split(), row[8:], strict=True))
            expected = {p: int(raw[p]) for p in ('i_valid', 'd_valid', 'retire_valid', 'halted')}
            if expected['i_valid']:
                expected['i_addr'] = int(raw['i_addr'], 16)
            if expected['d_valid']:
                for p in ('d_addr', 'd_write', 'd_wdata', 'd_mask'):
                    expected[p] = int(raw[p], 16)
            stimulus.append(dict(drive=drive, clocks=[], expect=expected))
            stimulus.append(dict(clocks=['clk']))
        elif kind == 'COMMIT':
            _, pc, insn, rd, data, target, cause = row
            expected.update(retire_pc=int(pc, 16), retire_insn=int(insn, 16),
                            retire_rd=int(rd), retire_data=int(data, 16),
                            retire_next=int(target, 16), retire_fault=int(cause))
    if len(stimulus) < 10:
        raise ValueError('no replay records')
    trace = work / f'{name}.json'
    trace.write_text(json.dumps(stimulus[:-1]))
    with (work / f'{name}.native.log').open('w') as log:
        subprocess.run(['sylc', 'sim', 'cores/parallax/core.syl', '--package-root', '.',
                        '--top', 'Parallax', '--param', f'LQ={depths[0]}',
                        '--param', f'SQ={depths[1]}', '--stimulus', trace,
                        '--vcd', work / f'{name}.vcd'], cwd=lab, stdout=log,
                       stderr=subprocess.STDOUT, check=True, timeout=180)
