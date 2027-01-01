#!/usr/bin/env python3
"""Run downstream firmware or self-test policy installation and removal."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_stream import HERE, LAB, run
from test_doorbell import check


def simulate(project, build, firmware, cache, disabled):
    installer = project/'cores/privileged/install_policy.py'
    if not installer.is_file():
        raise ValueError(f'expected CPU lab project with {installer}')
    if not disabled and not (project/'extensions/policy.syl').is_file():
        raise ValueError(f'missing {project}/extensions/policy.syl')
    if not firmware.is_file():
        raise ValueError(f'missing firmware {firmware}')
    if build.exists() or build.is_symlink():
        raise FileExistsError(f'expected fresh output directory: {build}')
    cmd = [sys.executable, '-B', installer,
           '--lab', project, '--out', build]
    if cache:
        cmd.append('--cache')
    if disabled:
        cmd.append('--disabled')
    run(*cmd, cwd=project)
    flags = [] if disabled else ['-DPOLICY']
    run('clang', '--target=riscv64', '-fuse-ld=lld', '-march=rv64ima_zicsr',
        '-mabi=lp64', '-nostdlib', '-Wl,-Ttext=0x80000000,--threads=1,--oformat=binary', *flags,
        '-o', 'test.bin', firmware, cwd=build)
    image = (build/'test.bin').read_bytes()
    if not 0 < len(image) <= 65536:
        raise ValueError(f'firmware size {len(image)} outside 1..65536 bytes')
    (build/'test_image.hex').write_text(image.ljust(65536, b'\0').hex(' '))
    run('iverilog', '-g2012', '-s', 'test_system', '-o', 'test', *flags,
        'core.sv', HERE/'test_system.sv', cwd=build)
    log = build/'test.log'
    with log.open('w') as f:
        run('vvp', 'test', cwd=build, stdout=f)
    trace = log.read_text()
    # Icarus may exit successfully on a generated $error.
    if any(line.startswith("ERROR:") for line in trace.splitlines()):
        raise ValueError(f"simulation error in {log}")
    return trace


def exercise(tmp, cache, disabled):
    build = tmp/f'build-{cache}-{disabled}'
    lines = simulate(tmp/'project', build,
                     HERE/'test_doorbell.S', cache, disabled).splitlines()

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


def self_test():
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


def main():
    cli = argparse.ArgumentParser(
        description='Run firmware on your project. With no arguments, check the shipped example only.',
        allow_abbrev=False)
    cli.add_argument('--lab', required=True, type=Path, help='editable CPU lab project root')
    cli.add_argument('--out', required=True, type=Path, help='fresh output directory')
    cli.add_argument('--firmware', required=True, type=Path, help='RV64IMA_Zicsr assembly source (.S)')
    cli.add_argument('--cache', action='store_true', help='enable physical I/D caches')
    cli.add_argument('--disabled', action='store_true', help='run SystemCore without the policy')
    if len(sys.argv) == 1:
        self_test()
        return
    args = cli.parse_args()
    try:
        trace = simulate(args.lab.resolve(), args.out.absolute(), args.firmware.resolve(),
                         args.cache, args.disabled)
    except subprocess.SubprocessError as error:
        log = args.out/'test.log'
        if log.is_file():
            print(log.read_text(), file=sys.stderr)
        sys.exit(str(error))
    except (ValueError, OSError) as error:
        cli.error(str(error))
    sys.stdout.write(trace)


if __name__ == '__main__':
    main()
