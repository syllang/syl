#!/usr/bin/env python3
"""Recompile faulty circuits. Each verdict is computed from fresh Icarus output."""

import argparse
import json
from pathlib import Path
import re
import shutil
import sys

HERE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HERE/'tools/matrix'))

from assemble import edit
from copy_bus import validate_dma
from processor import architecture, validate_cpu
from sim import check, command, number, save


def read(path):
    return json.loads(path.read_text())


def circuit_fault(folder, host, name, cycle):
    if name in ('early', 'late'):
        # Change the number of physical delay slots inside the shared multiplier.
        # The declared latency and all consumers remain unchanged.
        sign = '-' if name == 'early' else '+'
        edit(folder/'KillableMulLo.sv', '.SLOTS(LATENCY)', f'.SLOTS(LATENCY {sign} 1)')
        return
    if host == 'D':
        corrupt_dma(folder, name, cycle)
        return
    name_map = {'V0': {'swallow': 'retire', 'unknown': 'mul_issue'},
                'P0': {'swallow': 'commit0', 'unknown': 'issue_mul', 'wake': 'wake'}}
    signal = name_map[host][name]
    sv = folder/(host+'.sv')
    text = sv.read_text()
    before = f'  assign {signal} = '
    value = "1'bx" if name == 'unknown' else "1'b0"
    replacement = f"""  reg [31:0] fault_age;
  always @(posedge clk) fault_age <= rst ? 1 : fault_age + 1;
  assign {signal} = fault_age == {cycle} ? {value} : """
    check(text.count(before) == 1, 'missing-net', signal)
    sv.write_text(text.replace(before, replacement))


def corrupt_dma(folder, name, cycle):
    # A faulty interposer at the external memory boundary samples the previous
    # accepted write and presents it again in place of the following transaction.
    sv = folder/'bench.sv'
    text = sv.read_text()
    decl, = re.findall(r'^\w+ dut\(\.\*\);$', text, re.MULTILINE)
    fields = {'req_valid': 1, 'req_write': 1, 'req_addr': 32, 'req_data': 32, 'req_id': 8}
    lines = ['reg [31:0] fault_age;', 'always @(posedge clk) fault_age <= rst ? 1 : fault_age + 1;']
    connections = []
    for key, width in fields.items():
        lines.insert(0, f'wire [{width-1}:0] raw_{key};')
        connections.append(f'.{key}(raw_{key})')
        if name == 'duplicate-store':
            lines += [f'reg [{width-1}:0] held_{key};',
                      f'always @(posedge clk) if (raw_req_valid && req_ready && raw_req_write)'
                      f' held_{key} <= raw_{key};']
            value = 'held_'+key
        else:
            value = "1'bx" if key == 'req_valid' else 'raw_'+key
        lines.append(f'assign {key} = fault_age == {cycle} ? {value} : raw_{key};')
    lines.append(decl.replace('.*', ', '.join(connections+['.*'])))
    sv.write_text(text.replace(decl, '\n'.join(lines)))


def sample(folder, source, original):
    outputs = [p['name'] for p in read(source/'interface.json')['ports'] if p['direction'] == 'out']
    command(folder, ['iverilog', '-g2012', '-s', 'bench', '-o', 'mutant', '-f', 'filelist.f', 'bench.sv'])
    result = command(folder, ['vvp', 'mutant']).splitlines()
    channels = [dict(zip(outputs, map(number, line.split()[1:]), strict=True))
                for line in result if line.startswith('S ')]
    check(len(channels) == 2*len(original), 'sample-count', folder)
    # Only the environment's input sequence is reused. Both edge samples come from VVP.
    actual = [dict(cycle=i, drive=row['drive'], pre=channels[2*i], post=channels[2*i+1])
              for i, row in enumerate(original)]
    save(folder/'observed.json', actual)
    return actual


def check_drop(folder, source, host, got):
    import events
    expected = source/'expected.jsonl'
    header = json.loads(expected.read_text().splitlines()[0])
    events.write(folder/'observed.jsonl', header, architecture(host, got))
    report = events.compare(expected, folder/'observed.jsonl', prefix=folder/'difference')
    check(report['code'] == 'DIFF' and report['field'] == 'pc' and report['expected']['order'] == 0,
          'retire-verdict', report)
    check(events.replay(folder/'difference')['ok'], 'event-replay')
    return dict(code=report['code'], cycle=report['actual']['cycle'], order=0)


def validate_bus_ids(trace):
    # One outstanding ID per client. A second accepted command for that ID is illegal
    # until its previous response has transferred, regardless of the grant policy.
    pending = set()
    for row in trace[1:]:
        p, d = row['pre'], row['drive']
        if d['req_ready'] and p['req_valid']:
            check(p['req_id'] not in pending, 'duplicate-request', row['cycle'], p['req_id'])
            pending.add(p['req_id'])
        if d['rsp_valid'] and p['rsp_ready']:
            pending.remove(d['rsp_id'])
    check(not pending, 'bus-tail', pending)


def first_write_repeat(original):
    for i in range(1, len(original)-1):
        row = original[i]
        if (row['pre']['req_valid'] and row['pre']['req_write'] and row['drive']['req_ready']
                and original[i+1]['drive']['req_ready']):
            return i+1
    raise AssertionError('no consecutive ready window')


def clone(source, dest):
    dest.mkdir(parents=True)
    for file in (source/'rtl').iterdir():
        if file.suffix in ('.f', '.sv'):
            shutil.copyfile(file, dest/file.name)


def run(folder, source, host, seed):
    config = read(source/'endpoint.json')['config']
    original = [json.loads(l) for l in (source/'native.jsonl').read_text().splitlines()]
    control = folder/'control'
    clone(source, control)
    clean = sample(control, source, original)
    check(clean[1:] == original[1:] and clean[0]['post'] == original[0]['post'], 'control', source)
    expected = {}
    if host == 'D':
        validate_dma(original, config, seed)
        validate_bus_ids(original)
        cycle = next(row['cycle'] for row in original[1:] if row['pre']['req_valid'])
        expected['unknown'] = ('unknown', cycle)
        expected['duplicate-store'] = ('duplicate-request', first_write_repeat(original))
    else:
        metrics = validate_cpu(host, original, config)
        due, = metrics['products']
        commit = 'retire' if host == 'V0' else 'commit0'
        expected.update(early=('completion', due-1), late=('missing-completion', due),
                        unknown=('unknown', due-config['LATENCY']),
                        swallow=('DIFF', next(r['cycle'] for r in original[1:] if r['pre'][commit])))
        if host == 'P0':
            expected['wake'] = ('missing-wake', due)
    verdicts = {}
    for name, (cause, site) in expected.items():
        dest = folder/name
        clone(source, dest)
        circuit_fault(dest, host, name, site)
        got = sample(dest, source, original)
        if name == 'swallow':
            check(got[site]['pre'][commit] == 0, 'missed-fault', site)
            verdicts[name] = check_drop(dest, source, host, got)
            continue
        try:
            if host == 'D':
                if name == "duplicate-store":
                    validate_bus_ids(got)
                validate_dma(got, config, seed)
            else:
                validate_cpu(host, got, config)
        except AssertionError as exc:
            check(exc.args[:2] == (cause, site), 'failure-site', name, cause, site, exc.args)
            verdicts[name] = dict(code=cause, cycle=site, detail=list(exc.args[2:]))
        else:
            raise AssertionError('undetected', name)
    return verdicts


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('results', nargs='+', type=Path)
    parser.add_argument('--lab', type=Path, default=HERE)
    parser.add_argument('--candidate', action='append', choices=list('ABC'))
    parser.add_argument('--host', action='append', choices=['V0', 'P0', 'D'])
    parser.add_argument('--seed', type=int, default=20261230)
    parser.add_argument('--out', type=Path, required=True)
    opts = parser.parse_args()
    sys.path[:0] = [str(opts.lab), str(opts.lab/'tests')]
    opts.out.mkdir(parents=True)
    results = {}
    for candidate in opts.candidate or 'ABC':
        for host in opts.host or ['V0', 'P0', 'D']:
            prefix = f'{candidate}-{host}'
            key = prefix + ('-base' if host == 'D' else '-slow')
            source, = [root/key for root in opts.results if (root/key).is_dir()]
            results[prefix] = run(opts.out/prefix, source, host, opts.seed)
            print(prefix, len(results[prefix]), 'RTL faults', flush=True)
            save(opts.out/'faults.json', results)
