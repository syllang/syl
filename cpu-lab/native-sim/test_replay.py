#!/usr/bin/env python3
"""Run W4 or the legacy V2 archive from reset, save provenance, replay the earliest differing chunk."""
import argparse
import itertools
import json
import os
from pathlib import Path
import subprocess
import time

from test_accept import CHUNK, FIELDS, V2, W4_CHUNKS, check_images, check_pair, chunks, records, require, sha

HERE = Path(__file__).resolve().parent


def inspect_executable(exe, native):
    symbols = subprocess.check_output(['nm', '-C', exe], text=True)
    markers = ['VSystemCore', 'VerilatedContext', 'syl_sim::', 'JitStepper', 'cranelift_jit::']
    hits = {marker: next((s for s in symbols.splitlines() if marker in s), '') for marker in markers}
    require('qemu_' not in symbols.lower(), f'{exe} QEMU symbols')
    for marker in markers:
        require(bool(hits[marker]) == (native == (marker in markers[2:])),
                f'{exe} unexpected symbols for {marker}, use an unstripped release build')
    return hits


def run(command, images, path, limit, mode='detail', window=None, *, audit=False, extra_env=None):
    path.mkdir(parents=True)
    exe = Path(command[0]).resolve(strict=True)
    argv = [str(exe), *map(str, command[1:]), str(images), str(path), str(limit), mode]
    if window:
        argv += list(map(str, window))
    env = dict(os.environ, **(extra_env or {}))
    info = dict(argv=argv, sha256=sha(exe.read_bytes()), env={
        k: v for k, v in env.items() if k.startswith(('SYL_BOARD_', 'TEST_FAULT'))
    })
    native = len(command) > 1
    if audit:
        info['symbols'] = inspect_executable(exe, native)
    start = time.monotonic_ns()
    with (path / 'stdout.log').open('wb') as stdout, (path / 'stderr.log').open('wb') as stderr:
        proc = subprocess.Popen(argv, stdout=stdout, stderr=stderr, env=env)
        try:
            info['returncode'] = proc.wait()
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            info['elapsed_ns'] = time.monotonic_ns() - start
            (path / 'run.json').write_text(json.dumps(info, indent=2))
    require(info['returncode'] == 0, f'runner failed, see {path}/stderr.log')
    return json.loads((path / 'summary.json').read_text())


def first_diff(left, right):
    for a, b in itertools.zip_longest(records(left), records(right)):
        if a != b:
            cycle = min(x[0] for x in (a, b) if x)
            field = 'missing/extra event'
            if a and b and a[:2] == b[:2]:
                field = next(name for name, x, y in zip(FIELDS[a[1]].split(), a, b) if x != y)
            return dict(cycle=cycle, field=field, expected=a, actual=b)
    raise ValueError('no raw difference')


def replay(commands, images, paths, output, envs=(None, None)):
    logs = []
    for p in paths:
        count = json.loads((p / 'summary.json').read_text())['cycles']
        logs.append(chunks(p, count))
    mismatch = next(((a, b) for a, b in itertools.zip_longest(*logs) if a != b), None)
    if mismatch is None:
        return None
    if not all(mismatch):
        diff = dict(cycle=(mismatch[0] or mismatch[1])[0], field='EOF')
        (output / 'first_diff.json').write_text(json.dumps(diff, indent=2))
        return diff
    raw = []
    for cmd, original, row, env in zip(commands, logs, mismatch, envs, strict=True):
        start, end, digest = row
        directory = output / f'replay-{len(raw)}'
        run(cmd, images, directory, end, window=(start, end), extra_env=env)
        data = (directory / 'raw.bin').read_bytes()
        require(sha(data) == digest and chunks(directory, end) == original[:start // CHUNK + 1],
                f'non-repeatable chunk {row}')
        raw.append(data)
    if raw[0] == raw[1] and mismatch[0][1] != mismatch[1][1]:
        diff = dict(cycle=min(x[1] for x in mismatch), field='EOF')
    else:
        diff = first_diff(*raw)
    (output / 'first_diff.json').write_text(json.dumps(diff, indent=2))
    return diff


def check_w4_models(models, rtl, sylc):
    """Bind both generated executables to the requested source and cache setting."""
    compiler = sha(sylc.read_bytes())
    runner = sha((HERE / 'verilator.cpp').read_bytes())
    require(sha((HERE / 'rtl.sha256').read_bytes()) ==
            '963bb4aad6d1885354c6f8da79357c4af7dd1b5d77d18496dfda3d83fe9ffe2b',
            'W4 lock changed')
    for cache, exe in models:
        root = exe.resolve(strict=True).parents[2]
        doc = json.loads((root / 'manifest.json').read_text())
        require(doc['engine'] == 'verilator' and doc['cache'] is cache
                and doc['rtl_profile'] == 'w4' and doc['rtl'] == rtl,
                f'{exe} wrong W4 model')
        require(doc['executable_sha256'] == sha(exe.read_bytes()), f'{exe} binary changed')
        require(compiler == doc['sylc_sha256'], 'different W4 compiler')
        require(runner == doc['runner_sha256'], 'different W4 runner')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('cpu_lab', type=Path)
    p.add_argument('images', type=Path)
    p.add_argument('native', type=Path)
    p.add_argument('verilator_true', type=Path)
    p.add_argument('verilator_false', type=Path)
    p.add_argument('output', type=Path)
    p.add_argument('--phase', choices=['full', 'requests'], default='full')
    p.add_argument('--rtl-profile', choices=('w4', 'v2'), default='v2')
    a = p.parse_args()
    a.output.mkdir(parents=True)
    check_images(a.images)
    with (a.output / 'inputs.json').open('wb') as log:
        subprocess.run(['python3', HERE / 'verify_inputs.py', a.cpu_lab, a.images, '--rtl-profile', a.rtl_profile],
                       check=True, stdout=log)
    models = [(True, a.verilator_true), (False, a.verilator_false)]
    if a.rtl_profile == 'w4':
        rtl = json.loads((a.output / 'inputs.json').read_text())['rtl']
        check_w4_models(models, rtl, a.native.parent / 'sylc')
    for cache, exe in models:
        key = str(cache).lower()
        output = a.output / key
        cmds = [[exe], [a.native, a.cpu_lab, key, a.phase]]
        paths = [output / 'verilator', output / 'native']
        for cmd, path in zip(cmds, paths):
            result = run(cmd, a.images, path, 150000000, audit=True)
            if path == paths[1]:
                require(result['phase'] == a.phase, 'unexpected native execution phase')
        diff = replay(cmds, a.images, paths, output)
        require(not diff, f'{key} first difference {diff}')
        state = check_pair(cache, paths, rtl_profile=a.rtl_profile)
        subprocess.run(['python3', HERE / 'compare.py', *paths], check=True)
        result = dict(state, passed=True, rtl_profile=a.rtl_profile)
        if a.rtl_profile == 'w4':
            result['chunks_sha256'] = W4_CHUNKS[cache]
        else:
            result['v2_sha256'] = V2[cache][3]
        (output / 'accept.json').write_text(json.dumps(result, indent=2))
        print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
