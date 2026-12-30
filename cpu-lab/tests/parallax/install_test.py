"""Black-box installation and retirement test for one downstream operation."""

import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
INSTALL = LAB / 'cores/parallax/install.py'
SAMPLE = HERE / 'package'
PROGRAM = [
    0x02802c01, 0x02801c02,  # r1=11, r2=7
    None, None,               # r3=f(r1,r2), r4=f(r3,r2)
    0x001c0885, 0x001004a6,  # r5=r4*r2, r6=r5+r1
    0x54000800, None,         # BL with wrong-path custom operation
    0x00150027, 0x06488000,  # r7=link, IDLE
]


def check(test, *context):
    if not test:
        raise ValueError(context)


def build(root, name, text, reject=None):
    config = root / (name + '.toml')
    config.write_text(text)
    out = root / name
    cmd = [sys.executable, '-IB', INSTALL, config, '--work', out]
    result = subprocess.run(cmd, capture_output=True, text=True, timeout=90)
    (root / (name + '.log')).write_text(result.stdout + result.stderr)
    if reject:
        check(result.returncode != 0 and reject in result.stderr, name, result.stderr)
    else:
        check(result.returncode == 0, name, result.stderr)
    return out


def exercise(out, opcode, latency, native=False):
    words = PROGRAM.copy()
    for index, rd, lhs in [(2, 3, 1), (3, 4, 3), (7, 7, 1)]:
        words[index] = opcode | 2 << 10 | lhs << 5 | rd
    (out / 'image.hex').write_text(''.join(f'{w:08x}\n' for w in words))
    with (out / 'compile.log').open('w') as log:
        subprocess.run(['iverilog', '-g2012', '-s', 'core_test', '-o', 'sim', 'core.sv',
                        HERE / 'core_test.sv'], cwd=out, stderr=log, check=True)
    trace = subprocess.check_output(['vvp', 'sim', f'+words={len(words)}', '+seed=37',
                                     '+goal=-1', '+inject=0', '+events'], cwd=out, text=True)
    (out / 'trace.txt').write_text(trace)
    check('ERROR:' not in trace, trace)
    rows = [line.split() for line in trace.splitlines()]
    commits = [(int(r[2], 16), int(r[4]), int(r[5], 16), int(r[7]))
               for r in rows if r[0] == 'COMMIT']
    expect = [(0, 1, 11, 0), (4, 2, 7, 0)]
    if latency:
        first, second = (11 ^ 7, (11 ^ 7) ^ 7) if native else (3, -5)
        expect.extend([(8, 3, first, 0), (12, 4, second, 0),
                       (16, 5, second * 7, 0), (20, 6, second * 7 + 11, 0),
                       (24, 1, 0x8000001c, 0), (32, 7, 0x8000001c, 0), (36, 0, 0, 0)])
        issue = next(r for r in rows if r[0] == 'ISSUE' and r[3] == '80000008')
        dependent = next(r for r in rows if r[0] == 'ISSUE' and r[3] == '8000000c')
        wb = next(r for r in rows if r[0] == 'WB' and r[2] == issue[2])
        check(int(wb[1]) - int(issue[1]) == latency, issue, wb)
        check(wb[-1] == '1' and dependent[1] == wb[1] and dependent[-2] == wb[4], dependent, wb)
        check(any(r[0] == 'FLUSH' for r in rows), 'missing recovery')
    else:
        expect.append((8, 0, 0, 1))
    expected = [(0x80000000+p, rd, value & 0xffffffff, fault) for p, rd, value, fault in expect]
    check(commits == expected, commits, expected)
    print(out.name, len(commits), 'commits')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--native', type=Path, help='C sample profiles/c/bindings/extra.syl')
    args = parser.parse_args()
    root = args.work.resolve()
    root.mkdir(parents=True)
    text = (SAMPLE / 'profile_test.toml').read_text()
    spec = tomllib.loads(text)['operation']
    shutil.copyfile(SAMPLE / spec['source'], root / spec['source'])
    for latency in [1, 3, 6]:
        profile = text.replace('latency = 3', f'latency = {latency}')
        exercise(build(root, f'latency{latency}', profile), spec['opcode'], latency)
    # Check the actual write gate with the simulation assertions removed.
    out = root / 'latency3'
    with (out / 'tag_build.log').open('w') as log:
        subprocess.run(['iverilog', '-g2012', '-DSYNTHESIS', '-s', 'tag_test', '-o', 'tag',
                        'core.sv', HERE / 'tag_test.sv'], cwd=out, stderr=log, check=True)
    tag_trace = subprocess.check_output(['vvp', 'tag'], cwd=out, text=True)
    (out / 'tag.log').write_text(tag_trace)
    check('PASS stale tag' in tag_trace, tag_trace)
    if args.native:
        out = root / 'native'
        subprocess.run([sys.executable, '-IB', INSTALL, '--native', args.native,
                        '--work', out], check=True)
        exercise(out, spec['opcode'], 1, native=True)
        conflict = root / 'collision_test.syl'
        conflict.write_text(args.native.read_text().replace('0xfc020000', '0xfc000000'))
        clash = subprocess.run([sys.executable, '-IB', INSTALL, '--native', conflict,
                                '--work', root/'collision'], text=True, capture_output=True)
        (root / 'conflict.log').write_text(clash.stderr)
        check(clash.returncode != 0 and 'extra.syl' in clash.stderr and 'p0.syl' in clash.stderr,
              clash.stderr)
        conflict = subprocess.run([sys.executable, '-IB', INSTALL, SAMPLE / 'profile_test.toml',
                                   '--native', args.native, '--work', root / 'double'],
                                  text=True, capture_output=True)
        check(conflict.returncode != 0 and 'same execution slot' in conflict.stderr, conflict.stderr)
    exercise(build(root, 'uninstalled', 'lq=8\nsq=8\n'), spec['opcode'], 0)
    build(root, 'overlap', text.replace('0xfc020000', '0x00100000'), 'conflicts')
    build(root, 'late', text.replace('latency = 3', 'latency = 0'), 'latency expects')
    build(root, 'bad_name', text.replace('SumInverted', 'Misnamed'), 'Misnamed')


if __name__ == '__main__':
    main()
