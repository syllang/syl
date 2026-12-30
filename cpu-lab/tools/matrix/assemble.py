"""Materialize a single downstream package. No candidate test driver is imported."""

import json
import os
from pathlib import Path
from random import Random
import shutil

from sim import check, command, digest, save

HOSTS = {'V0': ('cores/inorder/v0.syl', 'V0', 'v0'),
         'P0': ('cores/ooo/p0.syl', 'P0', 'p0'),
         'D': ('bindings/d.syl', 'DmaTop', 'dma')}


def variants(host):
    if host == 'D':
        return dict(base=dict(N=2, RR=True, L=1), fixed=dict(N=3, RR=False, L=3))
    profiles = dict(base=dict(LATENCY=1), slow=dict(LATENCY=3))
    if host in ("V0", "P0"):
        profiles.update(sync=dict(LATENCY=3, RF=1), single=dict(LATENCY=3, RF=1, ADD1=False))
    return profiles


def edit(path, old, new):
    text = path.read_text()
    check(text.count(old) == 1, 'edit', path, old)
    path.write_text(text.replace(old, new))


def shuffle(path, random, predicate):
    lines = path.read_text().splitlines()
    indexes = [i for i, line in enumerate(lines) if predicate(line.strip())]
    values = [lines[i] for i in indexes]
    random.shuffle(values)
    for i, value in zip(indexes, values):
        lines[i] = value
    path.write_text('\n'.join(lines) + '\n')


def generate(lab, out, stem, config, random):
    profiles = out / 'profiles'
    profiles.mkdir()
    for path in (lab / 'profiles/b').iterdir():
        if path.suffix in {'.profile', '.pkg'}:
            shutil.copyfile(path, profiles / path.name)
    profile = profiles / (stem + '.profile')
    if config.get('LATENCY') == 3:
        edit(profiles / 'mul.pkg', 'KillableMulLo 1 wait', 'KillableMulLo 3 wait')
    if config.get('RF'):
        edit(profile, " 0 exclusive", " 1 exclusive")
    if config.get('ADD1') is False:
        edit(profile, "install high " + ("rv" if stem == "v0" else "la") + ".ADD4 fx.add4 early1", "")
    if config.get('N') == 3:
        edit(profile, '1 1 round 0', '1 3 fixed 0\ninstall ch2 dma.COPY dma.client channel2')
    if random:
        for path in sorted(profiles.iterdir()):
            shuffle(path, random, lambda line: line and not line.startswith('#'))
    dest = out / 'generated'
    command(out, [os.getenv('ASSEMBLY', 'syl-assembly'), 'generate', profile, dest],
            env=dict(os.environ, CPU_LAB=str(lab)))
    return dest / 'src'


def prepare(lab, out, candidate, host, config, perm=None):
    source, top, stem = HOSTS[host]
    compiler = os.getenv('SYLC', 'sylc')
    random = Random(perm) if perm is not None else None
    if candidate == 'B':
        root = generate(lab, out, stem, config, random)
        source, top = 'top.syl', 'B' + stem
    else:
        root = out / 'src'
        bindings = lab / ('manual' if candidate == 'A' else 'profiles/c') / 'bindings'
        name = ('d' if host == 'D' else stem) + '.syl'
        (root / 'bindings').mkdir(parents=True)
        shutil.copyfile(bindings / name, root / 'bindings' / name)
        if candidate == 'C':
            compiler = os.getenv('SYLC_C', compiler)
            if random:
                shuffle(root / 'bindings' / name, random,
                        lambda line: line.startswith(('@offer(', '@request(', '@depends(',
                                                     '@partition(', '@disjoint(')))
        for part in (['dma'] if host == 'D' else
                     ['cores/inorder' if host == 'V0' else 'cores/ooo', 'packages/mul', 'extensions']):
            shutil.copytree(lab / part, root / part,
                            ignore=shutil.ignore_patterns('standalone', 'syl.toml', 'build', 'tests'))
    params = [x for key, value in config.items() for x in ('--param', f'{key}={str(value).lower()}')]
    if candidate == 'B':
        params = []
    args = ['--package-root', str(root), str(root / source), '--top', top, *params]
    hashes = {str(path.relative_to(root)): digest(path.read_bytes()) for path in root.rglob('*.syl')}
    if host != 'D':
        shared = 'packages/mul/killable_mul_lo.syl'
        check(hashes.get(shared) == digest((lab / shared).read_bytes()), 'multiplier-hash')
    save(out / 'endpoint.json', dict(compiler=compiler, args=args, config=config, source=hashes))
    rtl = out / 'rtl'
    rtl.mkdir()
    command(out, [compiler, 'build', *args, '--out-dir', rtl, '--source-map', out / 'map.json'])
    metadata = json.loads((rtl / 'report.json').read_text())
    return compiler, args, metadata['top']


def source_check(mapping, hashes):
    for source in mapping['sources']:
        for key in list(hashes):
            if source['uri'].endswith('/' + key):
                check(source['sha256'] == hashes[key], 'source-hash', key)
    seen = set()
    for module in mapping['modules']:
        for symbol in module['symbols']:
            if symbol['kind'] != 'module':
                continue
            span = symbol.get('source')
            check(span and span['start_byte'] < span['end_byte'], 'missing-source', module['name'])
            seen.add(span['uri'])
    check(any('/bindings/' in uri for uri in seen), 'no-binding-source')


def bindings(out, candidate, compiler, args):
    endpoint = json.loads((out/'endpoint.json').read_text())
    source_check(json.loads((out/'map.json').read_text()), endpoint['source'])
    if candidate == 'A':
        return None
    if candidate == 'B':
        plan = json.loads((out/'generated/plan.json').read_text())
        check(plan, 'empty-plan')
    else:
        inspect = json.loads(command(out, [compiler, 'inspect', '--json', *args]))
        result = []
        for item in inspect['hierarchy']:
            for edge in item.get('assembly', []):
                for side in ('offer', 'request'):
                    loc = edge[side]
                    check(loc['byte_end'] > loc['byte_start'] and loc['uri'], 'missing-origin', edge)
                result.append((item['id'], edge['key'], edge['src'], edge['dst'],
                               edge['priority'], edge['capacity'], edge['rejected']))
        check(result, 'empty-native-bindings')
        plan = sorted(result)
    save(out/'normalized.json', plan)
    return digest((out/'normalized.json').read_bytes())
