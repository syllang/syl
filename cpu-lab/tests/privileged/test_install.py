#!/usr/bin/env python3
"""Install in a fresh project, check live policy, remove and verify fallback."""
from pathlib import Path
import shutil
import sys
import tempfile
from test_stream import HERE, LAB, run
from test_doorbell import check


def exercise(tmp, cache, disabled):
    project = tmp/'project'
    build = tmp/f'build-{cache}-{disabled}'
    cmd = [sys.executable, '-B', project/'cores/privileged/install_policy.py',
           '--lab', project, '--out', build]
    if cache:
        cmd.append('--cache')
    if disabled:
        cmd.append('--disabled')
    run(*cmd, cwd=tmp)
    flags = [] if disabled else ['-DPOLICY']
    run('clang', '--target=riscv64', '-fuse-ld=lld', '-march=rv64ima_zicsr',
        '-mabi=lp64', '-nostdlib', '-Wl,-Ttext=0x80000000,--oformat=binary', *flags,
        '-o', 'test.bin', HERE/'test_doorbell.S', cwd=build)
    image = (build/'test.bin').read_bytes()
    (build/'test_image.hex').write_text(image.ljust(65536, b'\0').hex(' '))
    run('iverilog', '-g2012', '-s', 'test_system', '-o', 'test', *flags,
        'core.sv', HERE/'test_system.sv', cwd=build)
    with (build/'test.log').open('w') as f:
        run('vvp', 'test', cwd=build, stdout=f)
    lines = (build/'test.log').read_text().splitlines()

    def rows(prefix):
        return [tuple(int(v, 16) for v in row.split()[1:])
                for row in lines if row.startswith(prefix+' ')]
    events = rows('event')
    source = (build/'sources.json').read_text()
    if disabled:
        assert 'extensions/policy.syl' not in source
        check(events, False)
    else:
        assert 'extensions/policy.syl' in source
        faults = [(r[8], r[9]) for r in events if r[6]]
        assert faults == [(13, 0x6000), (5, 0x7000), (2, 0x5c015073), (13, 0x5000)], faults
        changes = {r[4]: r[5] for r in events if r[4]}
        assert [changes[i] for i in range(10, 14)] == [0x1234, 0, 0x1234, 1]
        assert all(i not in changes for i in range(14, 17))
        policy = rows('policy')
        assert [r[1] for r in policy if r[2]] == [0x7c00d073, 0x5c0025f3, 0x5c00d073, 0x5c0026f3]
        assert [r[1:6] for r in policy if r[3] or r[5]] == [(0x5c00d073, 1, 1, 1, 1)]
        assert sum(r[6] for r in policy) == 2
    print(f'installed={not disabled} CACHE={cache} PASS')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        project = tmp/'project'
        (project/'extensions').mkdir(parents=True)
        for name in ('cores', 'packages'):
            (project/name).symlink_to(LAB/name, target_is_directory=True)
        (project/'extensions/fx.syl').symlink_to(LAB/'extensions/fx.syl')
        policy = project/'extensions/policy.syl'
        shutil.copyfile(HERE/'example/test_policy.syl', policy)
        for cached in (False, True):
            exercise(tmp, cached, False)
        policy.unlink()
        exercise(tmp, False, True)
