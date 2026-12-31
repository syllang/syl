"""Generate a new SystemCore reference model and capture resolved compiler commands."""
import argparse
import json
import os
import platform
import shlex
import shutil
import subprocess
import time
from pathlib import Path

from verify_inputs import HERE, RTL_LOCKS, check_rtl, digest

OPT = {'v2': None, 'os': '-Os', 'o3': '-O3', 'lto': '-O3 -flto', 'pgo': '-O3'}


def optimization_flags(log):
    """Capture flags in compiler order. The last -O flag wins in GCC."""
    result = {}
    for line in log.splitlines():
        if ' -c ' not in line or '.cpp' not in line:
            continue
        argv = shlex.split(line)
        flags = [token for token in argv if token.startswith('-O')]
        for token in argv:
            if token.endswith('.cpp') and flags:
                result[Path(token).name] = {'order': flags, 'effective': flags[-1]}
    return result


def build(args):
    lab = args.cpu_lab.resolve()
    root = args.build.resolve()
    rtl = root / 'rtl'
    obj = rtl / 'obj_dir'
    exe = obj / 'VSystemCore'
    runner = HERE / 'verilator.cpp'
    hashes = check_rtl(lab, args.rtl_profile)
    sylc = Path(shutil.which(os.environ.get('SYLC', 'sylc')) or 'sylc').resolve(strict=True)
    root.mkdir(parents=True)
    log = root / 'build.log'
    start = time.monotonic_ns()
    commands = []
    command_ns = []

    def run(command, cwd=root):
        command = list(map(str, command))
        commands.append({'argv': command, 'cwd': str(cwd)})
        with log.open('a') as output:
            print('$', shlex.join(command), file=output, flush=True)
            launched = time.monotonic_ns()
            result = subprocess.run(command, cwd=cwd, stdout=output, stderr=subprocess.STDOUT)
            command_ns.append(time.monotonic_ns() - launched)
        if result.returncode:
            raise SystemExit(f'{command[0]} failed, see {log}')

    run([sylc, 'build', '--package-root', lab, '--top', 'cores.privileged.system.SystemCore',
         '--param', f'CACHE={args.cache}', '--param', 'EXT=false', '--param', 'F=false',
         '--param', 'D=false', '--out-dir', 'rtl', lab / 'cores/privileged/system.syl'])
    frontend_ns = time.monotonic_ns() - start
    # Some Verilator Makefiles prepend OPT_FAST for the model but append
    # it for user code. Specify -Os in both places for a genuine size build.
    optimization = '-Os' if args.variant == 'os' else '-O3'
    flags = f'{optimization} -march=native -std=c++17 -DSIM_CACHE={int(args.cache == "true")}'
    ldflags = '-lcrypto'
    if args.variant == 'lto':
        flags += ' -flto'
        ldflags += ' -flto'
    run(['verilator', '-O3', '-CFLAGS', flags, '-LDFLAGS', ldflags,
         '--assert', '--threads', '1', '--x-initial', '0', '--x-assign', '0',
         '--cc', '--exe', '--top-module', 'SystemCore', '-f', 'filelist.f', runner], rtl)
    make = ['make', '-f', 'VSystemCore.mk']
    if OPT[args.variant]:
        make.append(f'OPT_FAST={OPT[args.variant]}')

    # Query the same makefile with the same command-line variable overrides.
    config = subprocess.check_output([*make, '--no-print-directory', '-s',
        '--eval=print_config: ; @echo "$(CXX)"; echo "$(OPT_FAST)"', 'print_config'],
        cwd=obj, text=True).splitlines()
    cxx, opt_fast = config[-2:]

    def version(*cmd):
        return subprocess.check_output([*cmd, '--version'], text=True).splitlines()[0]

    jobs = os.environ.get('SIM_BUILD_JOBS', '2')
    training = None
    if args.variant == 'pgo':
        # Identical object paths are required for GCC to find the right profiles.
        if 'g++' not in version(*shlex.split(cxx)):
            raise ValueError('pgo requires GCC g++')
        images = Path(os.environ['SIM_TRAIN_IMAGES']).resolve(strict=True)
        train_out = root / 'training'
        train_hashes = {name: digest(images / name) for name in
                        ('firmware.bin', 'Image', 'board.dtb', 'rootfs.cpio')}
        profile = root / 'profiles'
        profile.mkdir()
        generate = f'-fprofile-generate={profile}'
        run([*make, '-j', jobs, f'CXX={cxx} {generate}', f'LINK={cxx} {generate}'], obj)
        train_exe_hash = digest(exe)
        run([exe, images, train_out, os.environ.get('SIM_TRAIN_LIMIT', '150000000'), 'hot'])
        summary = json.loads((train_out / 'summary.json').read_text())
        if not summary['finished'] or summary['shutdown'] != 0x5555:
            raise ValueError('PGO training must complete cleanly')
        training = {'images': train_hashes, 'summary': summary,
                    'executable_sha256': train_exe_hash,
                    'profiles': {p.name: digest(p) for p in sorted(profile.glob('*.gcda'))}}
        if not training['profiles']:
            raise ValueError('GCC did not emit training profiles')
        # GCC needs the final binary rebuilt at the same path. Retain the
        # actual instrumented executable for independent provenance checks.
        trained = exe.rename(root / 'instrumented-VSystemCore')
        if digest(trained) != train_exe_hash:
            raise ValueError('instrumented binary changed during training')
        for pattern in ('*.o', '*.a'):
            for artifact in obj.glob(pattern):
                artifact.unlink()
        use = f'-fprofile-use={profile} -Werror=missing-profile -Werror=coverage-mismatch'
        make.append(f'CXX={cxx} {use}')
    run([*make, '-j', jobs], obj)
    build_ns = time.monotonic_ns() - start

    build_log = log.read_text()
    manifest = {
        'engine': 'verilator', 'variant': args.variant, 'training': training, 'cache': args.cache == 'true',
        'compiler': version(*shlex.split(cxx)), 'cxx': cxx, 'opt_fast': opt_fast,
        'verilator': version('verilator'), 'sylc': version(sylc), 'host': platform.platform(),
        'optimization_flags': optimization_flags(build_log),
        'unoptflat': build_log.count('%Warning-UNOPTFLAT'),
        'assertions': True, 'trace': False, 'threads': 1, 'init': 'zero',
        'clock_hz': 100000000, 'build_ns': build_ns,
        'commands': commands, 'command_ns': command_ns,
        'rtl_profile': args.rtl_profile, 'rtl': hashes,
        'frontend_ns': frontend_ns, 'runner_sha256': digest(runner),
        'sylc_sha256': digest(sylc), 'executable_sha256': digest(exe),
        'executable_bytes': exe.stat().st_size,
        'generated_sv': {p.name: digest(p) for p in sorted(rtl.glob('*.sv'))},
    }
    (root / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    print(exe)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cpu_lab', type=Path)
    parser.add_argument('build', type=Path)
    parser.add_argument('cache', choices=['true', 'false'])
    parser.add_argument('variant', nargs='?', choices=OPT, default='v2')
    parser.add_argument('--rtl-profile', choices=RTL_LOCKS, default='w4')
    build(parser.parse_args())
