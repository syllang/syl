#!/usr/bin/env python3
"""Run public A/B/C × V0/P0/D differential checks with auditable replay artifacts."""

import argparse
import json
import os
import shutil
from pathlib import Path
import sys
import traceback

sys.path.insert(0, str(Path(__file__).resolve().parent))

from assemble import HOSTS, bindings, prepare, variants
from copy_bus import copy_driver, validate_dma
from isolation import simultaneous
from processor import cpu_driver, reference, validate_cpu
from sim import check, digest, native, replay_sv, save


def evaluate(lab, out, candidate, host, config, seed, perm, mutate):
    compiler, args, top = prepare(lab, out, candidate, host, config, perm)
    plan = bindings(out, candidate, compiler, args)
    driver = copy_driver(config['N'], seed) if host == 'D' else cpu_driver(host)
    ports, trace = native(out, compiler, args, driver)
    actual = replay_sv(out/'rtl', top, ports, trace)
    arch = None
    if host == 'D':
        metrics = validate_dma(actual, config, seed)
        check(metrics == validate_dma(trace, config, seed), 'dma-divergence')
    else:
        arch = reference(out, host, actual, config, seed, compiler)
        metrics = validate_cpu(host, actual, config)
        check(metrics == validate_cpu(host, trace, config), 'cpu-divergence')
    save(out/'observed.json', metrics)
    faults = {}
    if mutate:
        from mutations import inject
        faults = inject(out, host, config, seed, actual, arch)
    # Pre-reset values can be undefined and are deliberately excluded.
    fingerprint = digest(json.dumps(actual[1:], sort_keys=True).encode())
    return dict(trace=fingerprint, bindings=plan, observed=metrics, faults=faults)


def inputs(lab, candidates):
    binaries = [os.environ.get('SYLC', 'sylc'), 'iverilog', 'vvp']
    if 'B' in candidates:
        binaries.append(os.environ.get('ASSEMBLY', 'syl-assembly'))
    if 'C' in candidates:
        binaries.append(os.environ.get('SYLC_C', binaries[0]))
    files = {name: digest(Path(location).read_bytes()) if (location := shutil.which(name)) else None
             for name in binaries}
    for key in ('manual', 'profiles/b', 'profiles/c', 'cores/inorder', 'cores/ooo', 'dma',
                'packages/mul', 'extensions', 'tests/oracle', 'events'):
        for path in (lab/key).rglob('*'):
            if path.is_file() and path.suffix in ('.syl', '.pkg', '.profile', '.py'):
                files[str(path.relative_to(lab))] = digest(path.read_bytes())
    return files


def contribution_hash(out, candidate, host):
    if candidate == 'C':
        files = sorted((out/'src/bindings').glob('*.syl'))
    else:
        profile = out/'profiles'/(HOSTS[host][2]+'.profile')
        files = [profile]
        for line in profile.read_text().splitlines():
            if line.startswith('use '):
                files.append(profile.with_name(line.split()[1]+'.pkg'))
    return digest(b'\0'.join(path.read_bytes() for path in sorted(files)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--lab', type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--candidate', action='append', choices=list('ABC'))
    parser.add_argument('--host', action='append', choices=list(HOSTS))
    parser.add_argument('--seed', type=int, default=20261230)
    parser.add_argument('--mutate', action='store_true')
    parser.add_argument('--permutations', type=int, default=0)
    opts = parser.parse_args()
    if opts.seed < 0 or opts.permutations < 0:
        parser.error("seed and permutation count must be nonnegative")
    lab, root = opts.lab.resolve(), opts.out.resolve()
    sys.path[:0] = [str(lab), str(lab/'tests')]
    root.mkdir(parents=True)
    results, endpoints = {}, {}
    candidates = opts.candidate or 'ABC'
    frozen = inputs(lab, candidates)
    save(root/'inputs.json', frozen)
    for candidate in candidates:
        for host in opts.host or HOSTS:
            profiles = variants(host)
            cases = [(key, value, None) for key, value in profiles.items()]
            if candidate != 'A':
                cases.append(('restore', profiles['base'], None))
                cases += [(f'perm-{i:02d}', profiles['base'], opts.seed+i)
                          for i in range(opts.permutations)]
            baseline = None
            declarations = set()
            for variant, params, perm in cases:
                name = f'{candidate}-{host}-{variant}'
                out = root / name
                out.mkdir()
                row = dict(config=params, seed=opts.seed, permutation=perm, ok=False)
                results[name] = row
                try:
                    row.update(evaluate(lab, out, candidate, host, params, opts.seed, perm,
                                        opts.mutate and variant in ('base', 'slow')))
                    if variant == 'base':
                        baseline = row
                    elif params == profiles['base']:
                        check(baseline is not None, 'missing-baseline')
                        for key in ('bindings', 'trace', 'observed'):
                            check(row[key] == baseline[key], 'configuration-leak', key)
                    else:
                        check(baseline is not None and row['trace'] != baseline['trace'],
                              'inert-configuration', variant)
                    if candidate != 'A' and (variant == 'base' or perm is not None):
                        signature = contribution_hash(out, candidate, host)
                        check(signature not in declarations, 'repeated-order', variant)
                        declarations.add(signature)
                        row['declarations'] = signature
                    if candidate != 'A' and variant in ('single', 'fixed'):
                        row['paired_cycles'] = simultaneous(host, root/f'{candidate}-{host}-base', out)
                    row['ok'] = True
                    if perm is None and variant != 'restore':
                        endpoints[name] = json.loads((out/'endpoint.json').read_text())
                except Exception as exc:
                    row['error'] = str(exc)
                    (out/'failure.log').write_text(traceback.format_exc())
                print(name, row.get('error', 'ok'), flush=True)
                save(root/'summary.json', results)
                save(root/'endpoints.json', endpoints)
    current = inputs(lab, candidates)
    if current != frozen:
        save(root/'changed.json', current)
        raise RuntimeError('input or tool changed during run')
    return int(not all(item['ok'] for item in results.values()))


if __name__ == '__main__':
    sys.exit(main())
