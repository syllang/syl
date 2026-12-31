#!/usr/bin/env python3
"""Exercise the public firmware runner from outside a downstream project."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_stream import HERE, LAB, run


def exercise(tmp):
    project = tmp/'user project'
    (project/'extensions').mkdir(parents=True)
    (project/'tests').mkdir()
    (project/'tests/privileged').symlink_to(HERE, target_is_directory=True)
    for name in ('cores', 'packages', 'extensions/fx.syl'):
        (project/name).symlink_to(LAB/name)
    runner = project/'tests/privileged/test_install.py'
    policy = project/'extensions/policy.syl'
    firmware = tmp/'test firmware.S'
    firmware.write_text((HERE/'test_doorbell.S').read_text())

    def invoke(out, *options, lab=project, error=None):
        # The process inherits a valid SDK even when --lab points elsewhere.
        result = subprocess.run(
            [sys.executable, '-IB', runner, '--lab', lab.name, '--out', out,
             '--firmware', firmware.name, *options], cwd=tmp,
            env={**os.environ, 'CPU_LAB': str(LAB)}, text=True, capture_output=True)
        if error:
            assert result.returncode and error in result.stderr, result
            assert 'PASS' not in result.stdout, result
            print(f'{out} rejected ({error})')
            return
        assert result.returncode == 0, result.stderr
        assert (tmp/out/'test.log').read_text() == result.stdout
        return [tuple(int(v, 16) for v in line.split()[1:])
                for line in result.stdout.splitlines() if line.startswith('event ')]

    invoke('wrong', lab=tmp/'absent', error='expected CPU lab project')
    invoke('missing', error='extensions/policy.syl')
    policy.write_text('cell Policy(\n')
    invoke('broken', error='policy.syl')
    assert policy.read_text() == 'cell Policy(\n'
    assert not (tmp/'broken/core.sv').exists()

    sample = (HERE/'example/test_policy.syl').read_text()
    assert sample.count('(va >> 12) eq 6') == 1
    policy.write_text(sample.replace('(va >> 12) eq 6', '(va >> 12) eq 8'))
    events = invoke('user build', '--cache')
    faults = [(r[8], r[9]) for r in events if r[6]]
    assert faults == [(5, 0x7000), (2, 0x5c015073), (13, 0x5000)], faults
    assert any(r[4] == 15 and not r[6] for r in events)
    build = tmp/'user build'
    manifest = json.loads((build/'install.json').read_text())
    assert manifest['sha256']['policy.syl'] == hashlib.sha256(policy.read_bytes()).hexdigest()
    direct = tmp/'direct'
    run(sys.executable, '-B', project/'cores/privileged/install_policy.py',
        '--lab', project, '--out', direct, '--cache')
    assert (direct/'core.sv').read_bytes() == (build/'core.sv').read_bytes()
    assert json.loads((direct/'install.json').read_text())['options'] == manifest['options']
    print('edited translation, manifest and direct RTL verified')
    original = (build/'test.log').read_bytes()
    invoke('user build', error='expected fresh output')
    assert (build/'test.log').read_bytes() == original

    policy.unlink()
    events = invoke('plain', '--disabled')
    assert [(r[8], r[9]) for r in events if r[6]] == [(2, 0x7c00d073)]
    assert 'extensions/policy.syl' not in (tmp/'plain/sources.json').read_text()
    print('removed policy verified')
    firmware.write_text('.text\n.global _start\n_start: .space 65537\n')
    invoke('oversize', '--disabled', error='firmware size')
    firmware.write_text('.text\n.global _start\n_start: li t0, 0x100000\nsw zero, 0(t0)\n')
    invoke('shutdown', '--disabled', error='bad shutdown')
    assert 'bad shutdown' in (tmp/'shutdown/test.log').read_text()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory))
