"""Four-state contract for the P0/P integer stimulus and trace adapters."""
from functools import wraps
import json
from pathlib import Path
import sys

if __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'tools/matrix'))
import sim


OPERATIONS = {'operation0', 'operation1'}
P_INPUTS = set('cmd_ready rsp_valid rsp_data rsp_err'.split())
P_OUTPUTS = set('cmd_valid cmd_write cmd_addr cmd_data cmd_mask rsp_ready drained '
                'store_error consumed trap store0 store_addr store_mask store_data'.split())
INPUTS = {'rst', 'advance'} | P_INPUTS
OUTPUTS = set('issue issue_mul issue_tag wb wb_tag wb_value wake redirect target empty'.split()) | P_OUTPUTS
for lane in (0, 1):
    INPUTS.update(f'{name}{lane}' for name in
                  ('valid', 'pc', 'insn', 'cmd_ready', 'respond', 'local_reset'))
    OUTPUTS.update(f'{name}{lane}' for name in
                   ('ready', 'token', 'cmd_valid', 'count', 'commit', 'tag',
                    'retire_pc', 'retire_insn', 'next_pc', 'rd', 'data'))


def unique_fields(pairs):
    obj = dict(pairs)
    sim.check(len(obj) == len(pairs), 'duplicate JSON field')
    return obj


def known(value, cycle, phase, name, width=1):
    if type(value) is not int or not 0 <= value < (1 << width):
        raise AssertionError('invalid pin', cycle, phase, name, value)


def stimulus(pins, cycle):
    """Validate before sim.native formats numbers. Its omitted inputs default to zero."""
    sim.check(type(pins) is dict and pins.keys() <= INPUTS, 'invalid drive fields', cycle)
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


def check_row(row, top=None):
    sim.check(type(row) is dict and row.keys() == {'cycle', 'drive', 'pre', 'post'},
              'invalid row fields')
    cycle = row['cycle']
    sim.check(type(cycle) is int and cycle >= 0, 'invalid cycle', cycle)
    for phase in ('pre', 'post'):
        fields = row[phase]
        sim.check(type(fields) is dict and fields.keys() <= OUTPUTS | OPERATIONS,
                  'invalid observation fields', cycle, phase)
    # Classify once for both phases. Even a single P-only signal requires
    # the complete set of P controls, including on the initial post sample.
    pins = stimulus(row['drive'], cycle)
    has_lsu = (P_INPUTS.intersection(pins) or P_OUTPUTS.intersection(row['pre']) or
               P_OUTPUTS.intersection(row['post']))
    installed = any(OPERATIONS.intersection(row[phase]) for phase in ('pre', 'post'))
    model = 'PInstalled' if installed else ('P' if has_lsu else 'P0')
    if installed:
        # The wrapper has two fixed classification outputs, even on a
        # non-retiring cycle. An unsampled initial pre may still be empty.
        for phase in ('pre', 'post'):
            if cycle == 0 and phase == 'pre' and not row[phase]:
                continue
            sim.check(OPERATIONS <= row[phase].keys(), 'missing operation pair', cycle, phase)
    sim.check(top is None or top == model, 'wrong model', cycle, top, model)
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
                if installed:
                    require(f'operation{i}', 3)
        if model != 'P0':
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
    return model


def checked_driver(factory):
    """Check every returned sample before any control can enter a Python branch."""
    @wraps(factory)
    def checked(*args, **kwargs):
        driver = factory(*args, **kwargs)
        pins = next(driver)
        cycle = 0
        model = None
        while True:
            row = yield stimulus(pins, cycle)
            model = check_row(row, model)
            sim.check(row['cycle'] == cycle, 'cycle', cycle)
            try:
                pins = driver.send(row)
            except StopIteration:
                return
            cycle += 1
    return checked


def replay_sv(folder, top, ports, rows):
    model = top if top in ('P', 'P0', 'PInstalled') else None
    for row in rows:
        model = check_row(row, model)
    try:
        rtl = sim.replay_sv(folder, top, ports, rows)
    except AssertionError as exc:
        if not exc.args or exc.args[0] != 'rtl-difference':
            raise
        # sim writes the entire trace before comparing. Only inactive X/Z
        # differences may be ignored. Recheck every other field and cycle.
        with (folder / 'sv.jsonl').open() as log:
            rtl = [json.loads(line, object_pairs_hook=unique_fields) for line in log]
    for ref, actual in zip(rows, rtl, strict=True):
        check_row(actual, model)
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
    parser.add_argument('--top', choices=('P', 'P0', 'PInstalled'), help='require this model from cycle zero')
    args = parser.parse_args()
    with args.trace.open() as stream:
        print('PASS', check_trace(stream, args.top), 'cycles')


def check_record(row, top):
    # Unlike sparse generator requests, persisted observations are sampled
    # after the simulator has filled control defaults. Missing valid bits
    # cannot be interpreted as proof that an unknown payload was inactive.
    drive = row['drive']
    required = INPUTS - {'pc0', 'pc1', 'insn0', 'insn1', 'rsp_data', 'rsp_err'}
    if top == 'P0':
        required -= P_INPUTS
    elif drive.get('rsp_valid') == 1:
        required.update(('rsp_data', 'rsp_err'))
    for i in (0, 1):
        if drive.get(f'valid{i}') == 1:
            required.update((f'pc{i}', f'insn{i}'))
    sim.check(required <= drive.keys(), 'missing sampled input', row['cycle'],
              sorted(required - drive.keys()))
    # Inactive payloads may be absent or contain X/Z. Nested objects,
    # null and booleans are never simulator pin values.
    for phase in ('pre', 'post'):
        for key, value in row[phase].items():
            if type(value) is int and value >= 0:
                continue
            sim.check(type(value) is str and set(value) <= set('01xXzZ')
                      and set(value) & set('xXzZ'), 'invalid sample', row['cycle'], phase, key)


def check_trace(stream, top=None):
    count = 0
    model = None
    for line in stream:
        row = json.loads(line, object_pairs_hook=unique_fields)
        model = check_row(row, model)
        sim.check(top is None or top == model or (top == 'P' and model == 'PInstalled'),
                  'wrong model', count, top, model)
        check_record(row, model)
        sim.check(row['cycle'] == count, 'cycle', count)
        count += 1
    sim.check(count > 0, 'empty trace')
    return count


if __name__ == '__main__':
    main()
