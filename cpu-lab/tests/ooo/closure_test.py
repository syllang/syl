"""Exercise timing-sensitive P/P0 paths on the four W3 configurations."""
import argparse
import os
from pathlib import Path
import shutil
import sys

LAB = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(LAB / 'tools/matrix'))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from sim import native, command, check
from pin_test import checked_driver, replay_sv

CONFIG = {'ooo': ('P0', 0, None), 'ooo-sync': ('P0', 1, None),
          'ooo-wrap': ('P', 0, 1), 'ooo-p': ('P', 1, 30)}


@checked_driver
def resets(rf):
    # A younger add writes back while the head CFU is stalled. Its result
    # must not terminate protection, even when the CFU targets r0.
    for unit, reset_cycle, rd in [(0, 5, 0), (1, 9, 2), (0, 2, 1)]:
        yield dict(rst=1)
        row = yield dict(valid0=1, insn0=0xfc010000 | (unit << 15) | rd,
                         valid1=1, insn1=0x02801c03, pc1=4)
        check(row['pre']['ready1'], 'dual dispatch')
        sends = 0
        for t in range(1, 13):
            row = yield {f'cmd_ready{unit}': int(t >= 7),
                         f'respond{unit}': int(t >= 9),
                         f'local_reset{unit}': int(t == reset_cycle)}
            p = row['pre']
            check(p[f'cmd_valid{unit}'] == (2 + rf <= t <= 7), 'offer', row)
            sends += p[f'cmd_valid{unit}'] and t >= 7
            check(not p[f'cmd_valid{1-unit}'] and not p[f'count{1-unit}'], 'isolation', row)
            check(p[f'count{unit}'] == (8 <= t <= 10), 'deferred reset', row)
            check(p['wb'] == (t in (3 + rf, 9)), 'writeback timing', row)
            if t == 9:
                check(p['wb_tag'] == 0 and p['wake'] == bool(rd), 'completion', row)
            check(p['commit0'] == p['commit1'] == (t == 10), 'precise commit', row)
            if t == 10:
                check((p['rd0'], p['data0'], p['rd1'], p['data1']) == (rd, 1, 3, 7),
                      'architectural values', row)
        check(sends == 1 and p['empty'], 'device did not drain')


@checked_driver
def hazards(rf):
    yield from resets(rf)
    yield dict(rst=1)
    # The independent r5 writer may issue while r3 is busy. Neither of
    # the two r3 inputs can become ready until the multiply broadcasts.
    # The later r3 writer must not change that older source mapping.
    words = [0x02800c01, 0x02801002, 0x001c0823, 0x00100c64,
             0x02800405, 0x00101083, 0x00100c06, 0x001c04c0]
    expected = [(1, 3), (2, 4), (3, 12), (4, 24), (5, 1), (3, 48), (6, 48), (0, 144)]
    issued, completed = {}, {}
    pos = retired = 0
    for t in range(48):
        pins = {}
        for i in range(2):
            if pos + i < len(words):
                pins[f'valid{i}'] = 1
                pins[f'insn{i}'] = words[pos + i]
                pins[f'pc{i}'] = 4 * (pos + i)
        row = yield pins
        p = row['pre']
        pos += sum(pins.get(f'valid{i}', 0) and p[f'ready{i}'] for i in range(2))
        if p['issue']:
            tag = p['issue_tag']
            check(tag not in issued, 'duplicate issue', row)
            issued[tag] = t
        if p['wb']:
            tag = p['wb_tag']
            check(tag in issued and tag not in completed, 'invalid completion', row)
            completed[tag] = t
            check(p['wake'] == (tag != 7), 'wrong wake', row)
        for i in range(2):
            if p[f'commit{i}']:
                check(p[f'tag{i}'] == retired and
                      (p[f'rd{i}'], p[f'data{i}']) == expected[retired], 'rename / bypass', row)
                retired += 1
        if retired == len(words) and p['empty']:
            break
    check(retired == len(words) and len(completed) == retired, 'not drained')
    check(issued[4] < issued[3], 'unrelated producer blocked', issued)
    # In RF0 the pending r5 result loses to MUL and holds the ALU slot.
    # Check the following contention-free double-source RAW edge instead.
    check(issued[5] == completed[3] + rf, 'same-cycle wake lost', issued, completed)


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument('--profile', choices=CONFIG, required=True)
    cli.add_argument('--root', type=Path, default=LAB / 'profiles/c')
    cli.add_argument('--out', type=Path, required=True)
    args = cli.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    for source in ('packages', 'extensions', 'cores/ooo', 'cores/lsu'):
        shutil.copytree(LAB / source, out / source)
    shutil.copytree(args.root / 'bindings', out / 'bindings')
    top, rf, bits = CONFIG[args.profile]
    compiler = os.getenv('SYLC', 'sylc')
    options = ['--package-root', '.', f'cores/ooo/{top.lower()}.syl', '--top', top,
               '--param', 'LATENCY=3', '--param', f'RF={rf}']
    if bits is not None:
        options += ['--param', f'GEN_BITS={bits}']
    ports, rows = native(out, compiler, options, hazards(rf))
    command(out, [compiler, 'emit', *options, '--out', 'core.sv'])
    (out / 'filelist.f').write_text('core.sv\n')
    replay_sv(out, top, ports, rows)
    print(args.profile, 'PASS cpu-ref + Icarus', len(rows), 'cycles')


if __name__ == '__main__':
    main()
