"""Explicit opt-in AOT board checks on the same SystemCore and boot images."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parents[1]
BLOCK = 65536


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('board', type=Path)
    p.add_argument('cpu_lab', type=Path)
    p.add_argument('images', type=Path)
    p.add_argument('output', type=Path)
    p.add_argument('--blocks', type=int, choices=range(1, 17), default=1)
    p.add_argument('--phase', choices=('full', 'requests'), default='full')
    args = p.parse_args()
    root = args.output.resolve()
    root.mkdir(mode=0o700)
    cache = root / 'objects'
    cache.mkdir(mode=0o700)
    with (root / 'inputs.json').open('w') as out:
        subprocess.run([sys.executable, HERE / 'verify_inputs.py', args.cpu_lab, args.images],
                       stdout=out, check=True)

    def run(label, hardware_cache, directory=None, *, restart=False, reject=None, flags=''):
        limit = BLOCK if restart else BLOCK * args.blocks
        path = root / label
        env = {k: v for k, v in os.environ.items() if not k.startswith('SYL_BOARD_')}
        engine = 'cpu-jit' if directory is None else 'cpu-aot'
        if directory is not None:
            env['SYL_BOARD_AOT_DIR'] = str(directory)
        env['SYL_BOARD_OPT'] = flags
        cmd = [args.board, args.cpu_lab, hardware_cache, args.phase, args.images, path, str(limit)]
        if restart:
            env['SYL_BOARD_RESTART'] = '1'
            cmd.append('hot')
        else:
            cmd.extend(['detail', '0', '65536'])
        log = root / f'{label}.log'
        with log.open('w') as stream:
            result = subprocess.run(cmd, env=env, stdout=stream, stderr=subprocess.STDOUT)
        if reject:
            if not result.returncode or reject not in log.read_text() or (path / 'summary.json').exists():
                raise ValueError(f'{label} did not reject as expected')
            return
        result.check_returncode()
        data = json.loads((path / 'summary.json').read_text())
        if (data['engine'] != engine or data['fallback'] is not None or data['cycles'] != limit
                or data['finished'] or data['restart'] != restart or not data['assertions']):
            raise ValueError(f'unexpected {label} status')
        if directory is not None:
            if (data['aot_edges'] != limit or data['jit_ns'] != 0 or
                    data['frontend_ns'] + data['aot_ns'] != data['compile_ns'] or
                    f'cache_hit={str(restart).lower()} ' not in log.read_text()):
                raise ValueError(f'unexpected {label} compiler or edge accounting')
        return path

    def compare(left, right):
        with (root / f'{right.name}-comparison.json').open('w') as out:
            subprocess.run([sys.executable, HERE / 'compare.py', left, right], stdout=out, check=True)
        a, b = (json.loads((path / 'summary.json').read_text()) for path in (left, right))
        if a['first_retire'] != b['first_retire']:
            raise ValueError('first retire mismatch')

    for setting in ['true', 'false']:
        compare(run(f'jit-{setting}', setting),
                run(f'aot-{setting}', setting, cache))
        compare(run(f'jit-restart-{setting}', setting, restart=True),
                run(f'aot-restart-{setting}', setting, cache, restart=True))
    damaged = root / 'damaged'
    shutil.copytree(cache, damaged)
    for digest in damaged.glob('*/sha256'):
        digest.write_text('invalid')
    run('bad-digest', 'true', damaged, reject='AOT artifact mismatch')
    run('bad-options', 'true', cache, reject='cpu-aot requires empty', flags='lazy')
    run('missing', 'true', root / 'absent', reject='forced cpu-aot (no fallback)')


if __name__ == '__main__':
    main()
