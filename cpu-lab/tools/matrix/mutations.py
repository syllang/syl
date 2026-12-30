"""Corrupt one observation or connection at a time. Unexpected errors never count."""

from copy import deepcopy
import json
from pathlib import Path
import shutil
import subprocess

from assemble import source_check
from copy_bus import validate_dma
from processor import validate_cpu
from sim import check, save


def duplicate_driver(out, host):
    endpoint = json.loads((out/'endpoint.json').read_text())
    args = endpoint['args'].copy()
    root = Path(args[1])
    dest = out / 'faults/duplicate-driver'
    source = dest / Path(args[2]).relative_to(root)
    shutil.copytree(root, dest, copy_function=shutil.copyfile)
    dest.chmod(0o755)
    text = source.read_text()
    key = {'V0': 'take0', 'P0': 'ready0', 'D': 'ready'}[host]
    # Inject in the selected cell body even when helpers follow it.
    start = text.index('{', text.index('cell ' + args[4]))
    source.write_text(text[:start+1] + f'\n    {key} := 0\n' + text[start+1:])
    args[1:3] = [str(dest), str(source)]
    cmd = [endpoint['compiler'], 'check', '--machine', *args]
    save(dest/'command.json', cmd)
    result = subprocess.run(cmd, cwd=dest, text=True, capture_output=True, timeout=90)
    (dest/'diagnostics.json').write_text(result.stderr)
    report = json.loads(result.stderr)
    error = report['diagnostics'][0]
    code = 'E_MIDDLE_DUPLICATE_HARDWARE_DRIVER'
    check(result.returncode == 1 and error['code'] == code and key in error['message'],
          'driver-not-detected', report)
    locations = [error['location'], *(note['location'] for note in error['related'])]
    lines = {loc['start_line'] for loc in locations if loc['uri'] == source.as_uri()}
    check(len(lines) >= 2 and text[:start].count('\n') + 2 in lines, 'driver-locations', lines)
    return dict(code=code, lines=sorted(lines))


def corrupt_events(out, host, header, frames):
    import events
    results = {}
    idx = [i for i, row in enumerate(frames) if row['arch']]
    first, last = idx[0], idx[-1]

    def reject(name, changed, code, cycle, **limits):
        prefix = out/'faults'/name
        actual = prefix.with_suffix('.jsonl')
        events.write(actual, header, changed)
        paths = (out/'expected.jsonl', actual)
        if name == 'reference-cut':
            paths = (actual, out/'actual.jsonl')
        result = events.compare(*paths, prefix=prefix, **limits)
        check(result['code'] == code and result['actual']['cycle'] == cycle,
              'mutation-site', name, cycle, result)
        check(events.replay(prefix)['ok'], 'mutation-replay', name)
        results[name] = dict(code=code, cycle=cycle)

    data = deepcopy(frames)
    data[first]['arch'][0]['gpr'][1] ^= 1
    reject('write-value', data, 'DIFF', first)
    data = deepcopy(frames)
    del data[first]['arch'][0]
    reject('swallow', data, 'ORDER', first if data[first]['arch'] else idx[1])
    if host == 'P0':
        data = deepcopy(frames)
        pair = next(i for i in idx if len(data[i]['arch']) == 2)
        data[pair]['arch'].reverse()
        reject('dual-order', data, 'ORDER', pair)
    reject('actual-cut', frames[:last], 'MISSING', last)
    reject('reference-cut', frames[:last], 'EXTRA', last)
    # Hold a valid stream back and renumber following edge samples.
    for name, position, field in [('first', first, 'FIRST_TIMEOUT'), ('idle', first+1, 'IDLE_TIMEOUT')]:
        data = deepcopy(frames)
        data[position:position] = [events.frame(0) for _ in range(5)]
        for i, row in enumerate(data):
            row['cycle'] = i
        budget = first+2 if name == 'first' else 2
        reject(name, data, field, budget if name == 'first' else first+1+budget, **{name: budget})
    return results


def inject(out, host, config, seed, trace, arch):
    directory = out/'faults'
    directory.mkdir()
    results = {'duplicate-driver': duplicate_driver(out, host)}

    def reject(name, obj, run, cause, site):
        try:
            run(obj)
        except AssertionError as failure:
            check(failure.args[:2] == (cause, site), 'mutation-site', name, cause, site, failure.args)
            results[name] = dict(code=cause, site=site, detail=list(failure.args[2:]))
            save(directory/(name+'.json'), obj)
            return
        raise AssertionError('mutation escaped', name)

    mapping = json.loads((out/'map.json').read_text())
    symbol = next(s for m in mapping['modules'] for s in m['symbols']
                  if s['kind'] == 'module' and '/bindings/' in s['source']['uri'])
    del symbol['source']
    hashes = json.loads((out/'endpoint.json').read_text())['source']
    reject('source', mapping, lambda obj: source_check(obj, hashes), 'missing-source', symbol['name'])

    if host == 'D':
        def check_bus(data):
            validate_dma(data, config, seed)
        data = deepcopy(trace)
        row = next(r for r in data[1:] if r['pre']['req_valid'])
        row['pre']['req_valid'] = 'x'
        reject('unknown', data, check_bus, 'unknown', row['cycle'])
        data = deepcopy(trace)
        row = next(r for r in data[1:] if r['pre']['req_valid'] and r['drive']['req_ready']
                   and r['pre']['req_write'])
        for prev in reversed(data[1:row['cycle']]):
            if not prev['pre']['req_valid'] or prev['drive']['req_ready']:
                break
            prev['pre']['req_data'] ^= 1
        row['pre']['req_data'] ^= 1
        reject('write-value', data, check_bus, 'write-data', row['cycle'])
        data = deepcopy(trace)
        data.insert(row['cycle'], deepcopy(trace[row['cycle']]))
        # A duplicate physical transfer is an additional handshake for the same in-flight ID.
        for i, item in enumerate(data):
            item['cycle'] = i
        try:
            check_bus(data)
        except AssertionError as exc:
            check(exc.args[0] in ('request-valid', 'priority', 'unexpected-request', 'response-ready')
                  and exc.args[1] == row['cycle']+1, 'duplicate-location', exc.args)
            results['duplicate-store'] = dict(code=exc.args[0], cycle=exc.args[1])
            save(directory/'duplicate-store.json', data)
        else:
            raise AssertionError('duplicate-store escaped')
    else:
        def check_cpu(data):
            validate_cpu(host, data, config)
        results.update(corrupt_events(out, host, *arch))
        data = deepcopy(trace)
        key = 'mul_issue' if host == 'V0' else 'issue_mul'
        issue = next(r['cycle'] for r in trace[1:] if r['pre'][key])
        due = issue + config['LATENCY']
        data[issue]['pre'][key] = 'x'
        reject('unknown', data, check_cpu, 'unknown', issue)
        if host == 'P0':
            data = deepcopy(trace)
            data[due]['pre']['wake'] = 0
            reject('wake', data, check_cpu, 'missing-wake', due)
        fields = ('mul_done', 'mul_tag') if host == 'V0' else ('wb', 'wb_tag', 'wake', 'wb_value')
        for change in (-1, 1):
            data = deepcopy(trace)
            for key in fields:
                data[due+change]['pre'][key] = trace[due]['pre'][key]
            data[due]['pre'][fields[0]] = 0
            if change == -1:
                reject('early', data, check_cpu, 'completion', due-1)
            else:
                reject('late', data, check_cpu, 'missing-completion', due)
    save(directory/'index.json', results)
    return results
