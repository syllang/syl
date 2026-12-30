"""Edge-by-edge native V0 checks against the public ISA oracle."""
import argparse
from collections import Counter
import json
from pathlib import Path
import random
import subprocess
import sys

LAB = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(LAB / 'tests'))
from oracle import Machine

Q = [0x00300093, 0x00400113, 0x022081b3, 0x00118233]


def reg(op, rd, a, b):
    return op | rd << 7 | a << 15 | b << 20


def addi(rd, a, n):
    return reg(0x13, rd, a, n & 4095)


def program(seed):
    rng = random.Random(seed)
    words = Q + [
        addi(7, 0, -1), reg(0x02000033, 7, 2, 4), reg(0x33, 8, 7, 3),
        addi(5, 0, 255), reg(0xb, 6, 1, 2), reg(0xb, 9, 5, 1),
        reg(0x100b, 10, 7, 2), reg(0x200b, 11, 3, 4),
        reg(0x0200200b, 12, 1, 4), reg(0x200b, 13, 11, 12),
        reg(0x33, 0, 13, 3), reg(0x33, 14, 0, 1),
    ]
    for _ in range(100):
        op = rng.choice([0x33, 0x40000033, 0x02000033, 0xb, 0x13])
        words.append(reg(op, *(rng.randrange(12) for _ in range(3))))
    return words


class Sim:
    def __init__(self, args, params, name):
        cmd = [args.sylc, 'sim', '--interactive', '--fail-on-x',
               '--package-root', str(args.bindings_root.resolve()),
               getattr(args, 'source', 'cores/inorder/v0.syl'), '--top', args.top]
        for k, v in params.items():
            cmd.extend(['--param', f'{k}={str(v).lower()}'])
        self.cmd = cmd
        self.p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  text=True, cwd=getattr(args, 'cwd', LAB))
        hello = json.loads(self.p.stdout.readline())
        self.ports = hello["ports"]
        self.outputs = [p['name'] for p in hello['ports'] if p['direction'] == 'out']
        self.defaults = {p['name']: 0 for p in hello['ports']
                         if p['direction'] == 'in' and not p['clock']}
        self.defaults.update(wb_ready=1, cmd_ready0=1, cmd_ready1=1, respond0=1, respond1=1)
        self.log = (args.out / (name + '.jsonl')).open('w')
        self.log.write(json.dumps(dict(config=params, sha256=hello['source_sha256']))+'\n')

    def step(self, **payload):
        print(json.dumps(dict(op='step', **payload)), file=self.p.stdin, flush=True)
        reply = json.loads(self.p.stdout.readline())
        assert reply['ok'], reply
        return {k: int(v, 2) for k, v in reply['values'].items()}

    def cycle(self, **inputs):
        drive = self.defaults | inputs
        binary = {k: format(v, 'b') for k, v in drive.items()}
        if drive['rst']:
            self.step(drive=binary, clocks=['clk'])
            out = {}
        else:
            out = self.step(drive=binary, read=self.outputs)
            self.step(clocks=['clk'])
        self.log.write(json.dumps([drive, out])+'\n')
        return out

    def close(self):
        self.p.stdin.close()
        self.log.close()
        assert self.p.wait() == 0


def run(sim, words, params, seed=None):
    oracle = Machine('rv32', words, fx=True)
    rng = random.Random(seed)
    sim.cycle(rst=1)
    admitted = retired = 0
    stats = Counter()
    pending = None
    for cycle in range(30 * len(words) + 100):
        drive = {}
        for lane in range(2):
            i = admitted + lane
            if i < len(words):
                drive.update({f'v{lane}': 1, f'pc{lane}': 4*i, f'insn{lane}': words[i]})
        if seed is not None:
            for port in ('wb_ready', 'cmd_ready0', 'cmd_ready1', 'respond0', 'respond1'):
                drive[port] = int(rng.randrange(4) != 0)
            drive['freeze'] = int(rng.randrange(5) == 0)
        o = sim.cycle(**drive)
        if pending is not None:
            tag, left = pending
            assert o['mul_done'] == (left == 0), (cycle, pending, o)
            if o['mul_done']:
                assert o['mul_tag'] == tag
                pending = None
            elif not drive.get('freeze'):
                pending = tag, left - 1
        else:
            assert not o['mul_done']
        if o['mul_issue']:
            assert pending is None
            pending = o['tag0'], params['LATENCY'] - 1
        if drive.get('freeze'):
            assert not (o['take0'] or o['retire'])
        assert not o['take1'] or o['take0']
        for lane in range(2):
            if o[f'take{lane}']:
                assert o[f'tag{lane}'] == admitted
                admitted += 1
        if o['retire']:
            expected = oracle.step()
            actual = [o['rd'], o['data']] if o['rd'] else None
            assert (o['token'], o['pc'], o['insn'], actual, o['trap']) == (
                retired, expected['pc'], expected['insn'], expected['gpr'],
                expected['kind'] == 'trap'), (cycle, expected, o)
            retired += 1
        for name in ('take1', 'raw', 'waw', 'bypassed', 'conflict', 'mul_done'):
            stats[name] += o[name]
        if retired == len(words):
            assert admitted == retired and pending is None
            assert not sim.cycle()['retire']
            return dict(cycles=cycle+1, **stats)
    raise AssertionError(('timeout', admitted, retired, o))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sylc', default='sylc')
    parser.add_argument('--top', default='V0')
    parser.add_argument('--bindings-root', type=Path, default=LAB/'manual')
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--seed', type=int, default=20261230)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    summary = {}
    for profile, overrides in (
        ('short', dict(LATENCY=1)), ('long', {}), ('sync', dict(RF=1)),
        ('no_forward', dict(BYPASS=False)), ('single', dict(DUAL=False)),
        ('primary', dict(ADD1=False)), ('secondary', dict(ADD0=False)),
    ):
        params = dict(LATENCY=3, RF=0) | overrides
        sim = Sim(args, params, profile)
        try:
            sample = run(sim, Q, params)
            mixed = run(sim, program(args.seed), params, args.seed)
            assert mixed['mul_done'] and mixed['raw']
            assert bool(mixed['take1']) == (profile != 'single')
            assert sample['bypassed'] or profile == 'no_forward'
            summary[profile] = dict(q=sample, mixed=mixed)
            print(profile, summary[profile], flush=True)
        finally:
            sim.close()
    assert summary['short']['q']['cycles'] < summary['long']['q']['cycles']
    assert summary['long']['q']['cycles'] < summary['sync']['q']['cycles']
    assert summary['long']['q']['cycles'] < summary['no_forward']['q']['cycles']
    assert summary['long']['q']['conflict']
    (args.out/'summary.json').write_text(json.dumps(summary, indent=2)+'\n')


if __name__ == '__main__':
    main()
