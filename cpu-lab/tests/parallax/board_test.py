"""Exercise the two optional issue/register placements against the VM."""

import argparse
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_test import HERE, LAB, check, fixtures, program, run, simulate


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--pipe', type=int, choices=[1, 2], required=True)
    args = parser.parse_args()
    out = args.work.resolve()
    out.mkdir(parents=True)
    subprocess.run(['sylc', 'cores/parallax', 'cores/lsu/lsu.syl', 'cores/lsu/queue.syl',
                    'packages/mul/killable_mul_lo.syl', '--top', 'Parallax', '--param', 'LQ=8',
                    '--param', 'SQ=8', '--param', f'PIPE={args.pipe}', '--out', out / 'core.sv'],
                   cwd=LAB, check=True)
    run(['iverilog', '-g2012', '-DPIPED', '-s', 'core_test', '-o', 'sim', 'core.sv',
         HERE / 'core_test.sv'], out, 'build.log')
    for name, (words, error) in fixtures().items():
        commits, _, stats = simulate(out, name, words, 37, error)
        print(name, len(commits), stats)
    for n in range(2):
        commits, _, stats = simulate(out, f'seed{n}', program(n, 120), n + 12)
        check(stats[0] and stats[3] and stats[5] and stats[6], n, stats)
        print('seed', n, len(commits), stats)


if __name__ == '__main__':
    main()
