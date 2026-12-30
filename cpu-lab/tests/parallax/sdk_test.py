"""Check split native P2 modules in a real, freshly initialized SDK project."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from install_test import check, exercise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sdk', required=True, type=Path, help='installed C SDK with products')
    parser.add_argument('--work', required=True, type=Path)
    args = parser.parse_args()
    sdk, work = args.sdk.resolve(), args.work.resolve()
    work.mkdir(parents=True)
    lab = work / 'lab'
    python = [sys.executable, '-IB']
    subprocess.run([*python, sdk / 'install.py', 'init', 'C', lab], check=True)
    check((lab / 'cores').is_symlink(), 'missing SDK link')
    script = Path('cores/parallax/install.py')
    native = lab / 'profiles/c/bindings/extra.syl'
    helper = 'extensions/logic_test.syl'
    env = dict(os.environ, SYLC=str(sdk / 'bin/sylc-c'))

    def build(name, *deps, reject=None, cwd=lab):
        out = work / name
        cmd = [*python, script if cwd == lab else lab / script, '--native', native,
               '--work', out]
        for dep in deps:
            cmd.extend(['--dependency', dep])
        result = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True,
                                timeout=90)
        (work / f'{name}.log').write_text(result.stdout + result.stderr)
        if reject:
            check(result.returncode and reject in result.stderr, name, result.stderr)
            return
        check(result.returncode == 0, name, result.stderr)
        exercise(out, 0xfc038000, 1, native=True)
        paths = json.loads((out / 'sources.json').read_text())
        check(Path(paths['bindings/extra.syl']) == native, paths)
        for target, src in [('extensions/fx.syl', 'extensions/fx.syl'),
                            ('bindings/p0.syl', 'profiles/c/bindings/p0.syl')]:
            frozen = sdk / 'cpu-lab' / src
            check(Path(paths[target]) == frozen and
                  (out / target).read_bytes() == frozen.read_bytes(), target)
        if deps:
            check(Path(paths[helper]) == lab / helper and
                  (out / helper).read_bytes() == (lab / helper).read_bytes(), paths)
        return (out / 'trace.txt').read_bytes()

    # Changes to these project copies must not replace fixed inputs.
    for item in ('extensions/fx.syl', 'profiles/c/bindings/p0.syl'):
        (lab / item).write_text('invalid local copy\n')
    moved = native.read_text().replace('0xfc020000', '0xfc038000')
    native.write_text(moved)
    reference = build('single')
    native.write_text('use extensions.logic_test.apply_xor\n' +
                      moved.replace('lhs xor rhs', 'apply_xor(lhs, rhs)'))
    build('missing', helper, reject='logic_test.syl')
    (lab / helper).write_text('map apply_xor(a: UInt<32>, b: UInt<32>) -> UInt<32> = a xor b\n')
    check(reference == build('split', helper), 'split changed events')
    check(reference == build('elsewhere', helper, cwd=work), 'cwd changed events')
    build('duplicate', helper, helper, reject='duplicate dependency')
    build('reserved', 'bindings/extra.syl', reject='duplicate dependency')
    build('traversal', '../extensions/logic_test.syl', reject='dependency expects')
    (work / 'outside_test.syl').write_bytes((lab / helper).read_bytes())
    (lab / 'extensions/outside_test.syl').symlink_to(work / 'outside_test.syl')
    build('escape', 'extensions/outside_test.syl', reject='dependency outside')
    subprocess.run([*python, sdk / 'install.py', 'verify', sdk], check=True)
    print('PASS SDK project modules, frozen sources, execution and rejection checks')


if __name__ == '__main__':
    main()
