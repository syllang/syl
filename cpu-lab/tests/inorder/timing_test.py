"""Corrupt the multiplier's physical depth without changing its contract."""
import argparse
import json
from pathlib import Path
import shutil
import tempfile

from v0_test import LAB, Q, Sim


def verify(sim, depth):
    sim.cycle(rst=1)
    pos = 0
    issue = None
    expected = 3
    for cycle in range(12):
        drive = {}
        for n in range(2):
            if pos+n < len(Q):
                drive.update({f'v{n}': 1, f'pc{n}': 4*(pos+n), f'insn{n}': Q[pos+n]})
        o = sim.cycle(**drive)
        pos += o['take0'] + o['take1']
        if o['mul_issue']:
            assert issue is None
            issue = cycle
            assert o['tag0'] == 2
        due = issue is not None and cycle == issue + expected
        if o['mul_done'] != due:
            assert depth != expected and issue is not None
            assert cycle - issue == min(expected, depth)
            assert o['mul_done'] == (depth < expected)
            return dict(issue=issue, first_error=cycle, expected=int(due), observed=o['mul_done'])
        if o['mul_done']:
            assert depth == expected and o['mul_tag'] == 2
            return dict(issue=issue, complete=cycle)
    raise AssertionError('no checked delivery')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sylc', default='sylc')
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--lab', type=Path, default=LAB)
    parser.add_argument('--bindings-root', type=Path, default=LAB/'manual')
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    results = {}
    # The compiler resolves local imports relative to its working directory.
    # Run from the isolated copy so a package root cannot mask a mutation.
    with tempfile.TemporaryDirectory(prefix='timing_') as tmp:
        root = Path(tmp)
        for path in ('cores/inorder', 'packages/mul', 'extensions'):
            source = (LAB if path == 'cores/inorder' else args.lab)/path
            shutil.copytree(source, root/path)
        (root/'bindings').mkdir()
        shutil.copyfile(args.bindings_root/'bindings/v0.syl', root/'bindings/v0.syl')
        args.bindings_root = root
        args.cwd = root
        args.top = 'V0'
        path = root/'packages/mul/killable_mul_lo.syl'
        source = path.read_text()
        pattern = 'place MulLoDelay<WIDTH, LATENCY>'
        assert source.count(pattern) == 1
        for depth in (3, 2, 4):
            changed = source if depth == 3 else source.replace(pattern, f'place MulLoDelay<WIDTH, {depth}>')
            path.write_text(changed)
            name = f'depth{depth}'
            sim = Sim(args, dict(LATENCY=3, RF=0), name)
            try:
                results[name] = verify(sim, depth)
            finally:
                sim.close()
    print(results)
    (args.out/'summary.json').write_text(json.dumps(results, indent=2)+'\n')


if __name__ == '__main__':
    main()
