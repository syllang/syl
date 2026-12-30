"""P0 single surviving port, CFU reset and W3 opcode reservation regressions."""
import argparse
import os
from pathlib import Path
import shutil
import sys

LAB = Path(os.getenv("CPU_LAB", Path(__file__).resolve().parents[2])).resolve()
sys.path.insert(0, str(LAB / 'tools/matrix'))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from sim import native, command, check
from pin_test import checked_driver, check_row, replay_sv


@checked_driver
def drive():
    yield dict(rst=1)
    # First accepted CFU is stalled. Reset the device during this stall.
    # The following response completes the instruction before local reset.
    yield dict(valid0=1, insn0=0xfc010001, valid1=1, insn1=0xfc018002, pc1=4)
    for t in range(1, 18):
        pins = dict(cmd_ready0=int(t >= 6), cmd_ready1=1, respond0=int(t >= 8),
                    respond1=1, local_reset0=int(t == 4), advance=1)
        yield pins
    first = dict(valid0=1, insn0=0xfc000823, pc0=8, valid1=1, insn1=0xfc000c64, pc1=12)
    row = yield first
    check(row['pre']['ready0'] and not row['pre']['ready1'], 'single surviving ADD4', row)
    row = yield dict(valid0=1, insn0=0xfc000c64, pc0=12)
    check(row['pre']['ready0'], 'second word blocked at head')
    for _ in range(8):
        yield {}


def verify(trace):
    commits = []
    sends = [0, 0]
    for row in trace[1:]:
        check_row(row)
        p = row['pre']
        for i in (0, 1):
            sends[i] += p[f'cmd_valid{i}'] and row['drive'][f'cmd_ready{i}']
            if p[f'commit{i}']:
                commits.append((p[f'rd{i}'], p[f'data{i}']))
    check(sends == [1, 1], 'command count', sends)
    check(commits == [(1, 1), (2, 1), (3, 2), (4, 4)], 'lost response', commits)
    check(p['count0'] == 0 and p['count1'] == 1 and p['empty'], 'drain', p)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--rf', type=int, choices=(0, 1), default=0)
    parser.add_argument('--root', type=Path, default=LAB / 'manual')
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    for source in ['packages', 'extensions', 'cores/ooo', 'cores/lsu']:
        shutil.copytree(LAB / source, out / source)
    for source in ['bindings', 'profiles']:
        if (args.root / source).is_dir():
            shutil.copytree(args.root / source, out / source)
    compiler = os.getenv('SYLC', 'sylc')
    options = ['--package-root', '.', 'cores/ooo/p0.syl', '--top', 'P0',
               '--param', 'ADD0=false', '--param', f'RF={args.rf}']
    ports, trace = native(out, compiler, options, drive())
    verify(trace)
    command(out, [compiler, 'emit', *options, '--out', 'core.sv'])
    (out / 'filelist.f').write_text('core.sv\n')
    verify(replay_sv(out, 'P0', ports, trace))

    shutil.copyfile(Path(__file__).with_name('decode_test.syl'), out / 'decode_test.syl')
    command(out, [compiler, 'emit', '--package-root', '.', 'decode_test.syl',
                  '--top', 'DecodeCheck', '--out', 'decode.sv'])
    command(out, ['yosys', '-p', 'read_verilog -sv decode.sv; prep -top DecodeCheck; '
                  'sat -verify -prove well_formed 1 -show w'])
    print('PASS P0 deferred reset, ADD1 only, P opcode reservation')


if __name__ == '__main__':
    main()
