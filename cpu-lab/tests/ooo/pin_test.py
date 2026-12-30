"""Four-state contract for the P0/P integer stimulus and trace adapters."""
from functools import wraps
import json
from pathlib import Path
import sys

if __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'tools/matrix'))
import sim


def known(value, cycle, phase, name, width=1):
    if type(value) is not int or not 0 <= value < (1 << width):
        raise AssertionError('invalid pin', cycle, phase, name, value)


def stimulus(pins, cycle):
    """Validate before sim.native formats numbers. Its omitted inputs default to zero."""
    pins = pins.copy()
    for key, value in pins.items():
        if key in ('pc0', 'pc1', 'insn0', 'insn1', 'rsp_data', 'rsp_err'):
            continue
        known(value, cycle, 'drive', key)
    for key, enable in [('pc0', 'valid0'), ('pc1', 'valid1'), ('insn0', 'valid0'),
                        ('insn1', 'valid1'), ('rsp_data', 'rsp_valid'), ('rsp_err', 'rsp_valid')]:
        if key not in pins:
            continue
        if (pins.get(enable, 0) == 0 and type(pins[key]) is str
                and set(pins[key]) <= set('01xXzZ') and set(pins[key]) & set('xXzZ')):
            # Only the integer adapter needs a concrete idle payload.
            pins[key] = 0
        known(pins[key], cycle, 'drive', key, 1 if key == 'rsp_err' else 32)
    return pins


def check_row(row):
    cycle = row['cycle']
    pins = stimulus(row['drive'], cycle)
    if cycle == 0 and pins.get('rst') != 1:
        raise AssertionError('missing initial synchronous reset')
    for phase in ('pre', 'post'):
        if cycle == 0 and phase == 'pre':
            continue
        p = row[phase]

        def require(name, width=1):
            known(p.get(name), cycle, phase, name, width)

        for name in ('issue', 'issue_mul', 'wb', 'wake', 'redirect', 'empty'):
            require(name)
        if p['redirect'] == 1:
            require('target', 32)
        if p['issue'] == 1:
            require('issue_tag', 32)
        if p['wb'] == 1:
            require('wb_tag', 32)
            require('wb_value', 32)
        for i in (0, 1):
            require(f'cmd_valid{i}')
            require(f'count{i}', 32)
            # Space depends on the opcode, which is unspecified on idle lanes.
            if pins.get(f'valid{i}', 0) == 1:
                require(f'ready{i}')
                if p[f'ready{i}'] == 1:
                    require(f'token{i}', 32)
            require(f'commit{i}')
            if p[f'commit{i}'] == 1:
                for field in ('tag', 'retire_pc', 'retire_insn', 'next_pc'):
                    require(f'{field}{i}', 32)
                require(f'rd{i}', 5)
                require(f'data{i}', 32)
        if 'rsp_valid' in pins or 'cmd_valid' in p:
            for name in ('cmd_valid', 'rsp_ready', 'drained', 'store_error', 'consumed',
                         'trap', 'store0'):
                require(name)
            if p['cmd_valid'] == 1:
                require('cmd_write')
                require('cmd_addr', 32)
                require('cmd_mask', 4)
                require('cmd_data', 32)
            if p['store0'] == 1:
                require('store_addr', 32)
                require('store_mask', 4)
                require('store_data', 32)


def checked_driver(factory):
    """Check every returned sample before any control can enter a Python branch."""
    @wraps(factory)
    def checked(*args, **kwargs):
        driver = factory(*args, **kwargs)
        pins = next(driver)
        cycle = 0
        while True:
            row = yield stimulus(pins, cycle)
            check_row(row)
            try:
                pins = driver.send(row)
            except StopIteration:
                return
            cycle += 1
    return checked


def replay_sv(folder, top, ports, rows):
    for row in rows:
        check_row(row)
    try:
        rtl = sim.replay_sv(folder, top, ports, rows)
    except AssertionError as exc:
        if not exc.args or exc.args[0] != 'rtl-difference':
            raise
        # sim writes the entire trace before comparing. Only inactive X/Z
        # differences may be ignored. Recheck every other field and cycle.
        with (folder / 'sv.jsonl').open() as log:
            rtl = [json.loads(line) for line in log]
    for ref, actual in zip(rows, rtl, strict=True):
        check_row(actual)
        sim.check(actual['cycle'] == ref['cycle'] and actual['drive'] == ref['drive'],
                  'wrong replay input', ref['cycle'])
        for phase in ('pre', 'post'):
            if ref['cycle'] == 0 and phase == 'pre':
                continue
            sim.check(ref[phase].keys() == actual[phase].keys(), 'missing output', phase)
            for key, value in ref[phase].items():
                other = actual[phase][key]
                if type(value) is int and type(other) is int:
                    sim.check(value == other, 'rtl-difference', ref['cycle'], phase,
                              key, value, other)
    return rtl


def main():
    import argparse
    parser = argparse.ArgumentParser(description='Validate complete P/P0 native or SV JSONL samples')
    parser.add_argument('trace', type=Path)
    args = parser.parse_args()
    count = 0
    with args.trace.open() as stream:
        for line in stream:
            row = json.loads(line)
            sim.check(type(row['cycle']) is int and row['cycle'] == count, 'cycle', count)
            check_row(row)
            count += 1
    sim.check(count > 0, 'empty trace')
    print('PASS', count, 'cycles')


if __name__ == '__main__':
    main()
