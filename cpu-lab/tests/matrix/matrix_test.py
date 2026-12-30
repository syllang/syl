#!/usr/bin/env python3
"""Audit public matrix artifacts without trusting an exit code or saved verdict."""

import argparse
import json
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HERE/'tools/matrix'))

from assemble import HOSTS, source_check, variants
from copy_bus import validate_dma
from processor import reference, validate_cpu
from run import contribution_hash
from sim import check, digest


def read(path):
    return json.loads(path.read_text())


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def binding_view(out, candidate):
    if candidate == 'A':
        return None
    if candidate == 'B':
        plan = read(out/'generated/plan.json')
        check(plan == read(out/'normalized.json'), 'normalized-plan', out)
        return plan
    inspect, = [json.loads(line) for line in (out/'build.log').read_text().splitlines()
                if line.startswith('{') and '"hierarchy"' in line]
    connections = []
    for item in inspect['hierarchy']:
        for edge in item.get('assembly', []):
            connections.append([item['id'], edge['key'], edge['src'], edge['dst'],
                                edge['priority'], edge['capacity'], edge['rejected']])
    check(connections, 'no-connections', out)
    return sorted(connections)


def mutations(out, host, config, seed):
    import events
    faults = out/'faults'
    report = read(faults/'index.json')
    common = {'duplicate-driver', 'source', 'unknown', 'write-value'}
    extra = {'duplicate-store'} if host == 'D' else {
        'swallow', 'first', 'idle', 'actual-cut', 'reference-cut', 'early', 'late'}
    if host == 'P0':
        extra.update(('dual-order', 'wake'))
    check(set(report) == common | extra, 'missing-fault', out, set(report))
    for name, site in report.items():
        if name == 'duplicate-driver':
            error = read(faults/name/'diagnostics.json')['diagnostics'][0]
            check(error['code'] == site['code'] == 'E_MIDDLE_DUPLICATE_HARDWARE_DRIVER',
                  'driver', out)
            continue
        if (faults/name/'failure.json').exists():
            replay = events.replay(faults/name)
            check(replay['ok'] and replay['observed']['code'] == site['code']
                  and replay['observed']['actual']['cycle'] == site['cycle'], 'replay', out, name)
            continue
        obj = read(faults/(name+'.json'))
        try:
            if name == 'source':
                source_check(obj, read(out/'endpoint.json')['source'])
            elif host == 'D':
                validate_dma(obj, config, seed)
            else:
                validate_cpu(host, obj, config)
        except AssertionError as exc:
            check(exc.args[:2] == (site['code'], site.get('site', site.get('cycle'))),
                  'replay-location', out, name, site, exc.args)
        else:
            raise AssertionError('replay-escaped', out, name)
    return len(report)


def replay(out, config, host, seed):
    endpoint = read(out/'endpoint.json')
    check(endpoint['config'] == config, 'config', out)
    root = out/('generated/src' if (out/'generated').exists() else 'src')
    for path, expected in endpoint['source'].items():
        check(digest((root/path).read_bytes()) == expected, 'source', out, path)
    source_check(read(out/'map.json'), endpoint['source'])
    actual = rows(out/'rtl/sv.jsonl')
    native = rows(out/'native.jsonl')
    check(len(actual) > 1 and native[1:] == actual[1:] and native[0]['post'] == actual[0]['post'],
          'rtl-difference', out)
    check(actual[0]['drive']['rst'] and all(not row['drive']['rst'] for row in actual[1:]),
          'reset', out)
    check([row['cycle'] for row in actual] == list(range(len(actual))), 'cycle', out)
    if host == 'D':
        validate_dma(actual, config, seed)
    else:
        validate_cpu(host, actual, config)
        with tempfile.TemporaryDirectory() as folder:
            reference(Path(folder), host, actual, config, seed, endpoint['compiler'])
    return digest(json.dumps(actual[1:], sort_keys=True).encode())


def paired(base, changed):
    combined = rows(changed/'isolation/native.jsonl')
    for prefix, run in [('left_', base), ('right_', changed)]:
        for row in rows(run/'native.jsonl')[1:]:
            for phase in ('pre', 'post'):
                for key, value in row[phase].items():
                    check(combined[row['cycle']][phase][prefix+key] == value,
                          'isolation', run, phase, key, row['cycle'])


def audit(opts):
    sys.path[:0] = [str(opts.lab), str(opts.lab/'tests')]
    index, images = {}, {}
    for candidate in opts.candidate or 'ABC':
        for host in opts.host or HOSTS:
            key = f'{candidate}-{host}'
            roots = [root for root in opts.results if (root/(key+'-base')).is_dir()]
            check(len(roots) == 1, 'missing-or-duplicate-run', key)
            root, = roots
            check(not (root/'changed.json').exists(), 'changed-input', root)
            cases = variants(host)
            if candidate != 'A':
                cases['restore'] = cases['base']
                cases.update({f'perm-{i:02d}': cases['base'] for i in range(opts.permutations)})
            orders, count, records = set(), 0, {}
            for variant, config in cases.items():
                out = root/(key+'-'+variant)
                check(not (out/'failure.log').exists(), 'recorded-failure', out)
                fingerprint = replay(out, config, host, opts.seed)
                view = binding_view(out, candidate)
                if variant == 'base':
                    base, signature, plan = out, fingerprint, view
                if config == cases['base']:
                    check((signature, plan) == (fingerprint, view), 'order-change', out)
                    if candidate != 'A' and variant != 'restore':
                        declaration = contribution_hash(out, candidate, host)
                        check(declaration not in orders, 'order-reuse', out)
                        orders.add(declaration)
                if variant in ('single', 'fixed') and candidate != 'A':
                    paired(base, out)
                if variant in ('base', 'slow'):
                    count += mutations(out, host, config, opts.seed)
                if host != 'D':
                    mul = read(out/'endpoint.json')['source']['packages/mul/killable_mul_lo.syl']
                    check(images.setdefault('mul', mul) == mul, 'multiplier-hash', out)
                records[variant] = dict(trace=fingerprint, endpoint=digest((out/'endpoint.json').read_bytes()))
            index[key] = dict(runs=records, mutations=count, permutations=max(0, len(orders)-1))
            print(key, len(cases), 'runs', count, 'faults', flush=True)
    if opts.index:
        with opts.index.open('x') as stream:
            print(json.dumps(index, sort_keys=True, indent=2), file=stream)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('results', nargs='+', type=Path)
    parser.add_argument('--lab', type=Path, default=HERE)
    parser.add_argument('--candidate', action='append', choices=list('ABC'))
    parser.add_argument('--host', action='append', choices=list(HOSTS))
    parser.add_argument('--permutations', type=int, default=20)
    parser.add_argument('--seed', type=int, default=20261230)
    parser.add_argument('--index', type=Path)
    audit(parser.parse_args())
