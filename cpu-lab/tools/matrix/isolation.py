"""Elaborate two configurations of the same host in a single simulation session."""

import json
from pathlib import Path

from assemble import HOSTS
from sim import check, native, save


def simultaneous(host, base, changed):
    source, cell, _ = HOSTS[host]
    endpoint = json.loads((base/'endpoint.json').read_text())
    folder = changed/'isolation'
    folder.mkdir()
    top = folder/'pair.syl'
    params = dict(V0=('1, 0', '3, 1, true, true, true, false'),
                  P0=('1, 0', '3, 1, true, false'), D=('2, true, 1, D', '3, false, 3, D'))
    ports = ['clk: in Clock<D>', 'rst: in Reset<D>'] if host == 'D' else [
        'clk: in Clock', 'rst: in Reset<Sync, ActiveHigh>']
    places, vectors = [], {}
    for prefix, run, param in zip(('left_', 'right_'), (base, changed), params[host], strict=True):
        vectors[prefix] = [json.loads(line) for line in (run/'native.jsonl').read_text().splitlines()]
        pins = ['clk: clk', 'rst: rst']
        for item in json.loads((run/'interface.json').read_text())['ports']:
            name, width = item['name'], item['width']
            if name in ('clk', 'rst'):
                continue
            kind = 'Bit' if width == 1 else f'UInt<{width}>'
            ports.append(f"{prefix}{name}: {item['direction']} {kind}")
            pins.append(f'{name}: {prefix}{name}')
        places.append(f"place {cell}<{param}>(\n        " + ',\n        '.join(pins) + '\n    )')
    domain = '<D: Domain>' if host == 'D' else ''
    path = Path(source).with_suffix('').as_posix().replace('/', '.')
    top.write_text(f'use {path}.{cell}\ncell Pair{domain}(\n    ' + ',\n    '.join(ports)
                   + '\n) {\n    ' + '\n    '.join(places) + '\n}\n')

    def drive():
        for cycle in range(max(map(len, vectors.values()))):
            pins = {'rst': int(cycle == 0)}
            for prefix, trace in vectors.items():
                if cycle < len(trace):
                    pins.update({prefix+k: v for k, v in trace[cycle]['drive'].items() if k != 'rst'})
            yield pins

    args = [*endpoint['args'][:2], str(top), '--top', 'Pair']
    save(folder/'endpoint.json', dict(compiler=endpoint['compiler'], args=args))
    _, combined = native(folder, endpoint['compiler'], args, drive())
    for prefix, trace in vectors.items():
        for row in trace[1:]:
            cycle = row['cycle']
            for phase in ('pre', 'post'):
                for key, value in row[phase].items():
                    observed = combined[cycle][phase][prefix+key]
                    check(value == observed, 'cross-configuration', prefix, cycle, phase, key, value, observed)
    return len(combined)
