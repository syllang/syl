"""Independent ISA comparison plus explicit timing and recovery challenges."""
import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess

from v0_test import LAB, Machine, Sim, addi, program, reg, run


def replay(sim, directory):
    # Require every output (including stall and ownership signals) to agree.
    cmd = [sim.cmd[0], 'emit', *sim.cmd[4:], '--out', str(directory/'top.sv')]
    subprocess.run(cmd, cwd=LAB, check=True)
    bench = ['module test;']
    widths = {}
    for port in sim.ports:
        name = port['name']
        widths[name] = port['width']
        kind = 'reg' if port['direction'] == 'in' else 'wire'
        bench.append(f"{kind} [{widths[name]-1}:0] {name};")
    bench.extend(['V11 dut(.*);', 'initial begin clk = 0;'])
    for cycle, row in enumerate(Path(sim.log.name).read_text().splitlines()[1:]):
        drive, out = json.loads(row)
        bench.extend(f"{k} = {widths[k]}'d{v};" for k, v in drive.items())
        bench.append('#1;')
        for k, v in out.items():
            bench.append(f'if ({k} !== {widths[k]}\'d{v}) $fatal(1, "cycle {cycle} {k} got %h", {k});')
        bench.append('clk = 1; #1; clk = 0; #1;')
    bench.extend(['$finish;', 'end', 'endmodule'])
    (directory/'replay_test.sv').write_text('\n'.join(bench)+'\n')
    with (directory/'compile.log').open('w') as log:
        subprocess.run(['iverilog', '-g2012', '-s', 'test', '-o', 'dut', 'top.sv',
                        'replay_test.sv'], cwd=directory, stderr=log, check=True)
    subprocess.run(['vvp', 'dut'], cwd=directory, check=True)


def pair(i, words):
    drive = {}
    for n in range(2):
        if i+n < len(words):
            drive.update({f'v{n}': 1, f'pc{n}': (i+n)*4, f'insn{n}': words[i+n]})
    return drive


def memory(sim):
    words = [
        addi(1, 0, 64), addi(2, 0, -2),
        reg(0x2023, 0, 1, 2), reg(0x2003, 3, 1, 0),
        reg(0x4003, 4, 1, 1), reg(0x1003, 5, 1, 2),
        reg(0x463, 0, 2, 3), reg(0x200b, 6, 1, 2),  # taken BEQ skips CFU0
        reg(0x1463, 0, 2, 3), addi(7, 4, 1),       # BNE falls through
        reg(0x2023, 0, 1, 7), reg(0x2003, 8, 1, 0),
        reg(0x2003, 9, 1, 2), addi(10, 0, 123),   # misaligned LW kills companion
    ]
    ref = Machine('rv32', words, fx=True)
    sim.cycle(rst=1)
    fetch = 0
    storage = {}
    pending = None
    stalls = 0
    stalled = None
    stats = Counter()
    for cycle in range(180):
        drive = pair(fetch, words)
        drive['wb_ready'] = int(cycle % 5 != 3)
        drive['freeze'] = int(cycle % 7 == 4)
        drive['cmd_ready'] = int(stalls >= 2)
        if pending:
            token, due, value = pending
            drive.update(rsp_valid=1, rsp_id=token if cycle >= due else token ^ 1,
                         rsp_data=value)
        o = sim.cycle(**drive)
        assert not o['cmd_valid0'] and not o['count0']
        assert not (o['take1'] and not o['take0'])
        fetch += o['take0'] + o['take1']
        if o['redirect']:
            fetch = o['next_pc'] // 4
            stats['redirect'] += 1
        command = tuple(o[k] for k in ('cmd_id', 'cmd_addr', 'cmd_mask', 'cmd_data', 'cmd_write'))
        if stalled:
            assert o['cmd_valid'] and command == stalled
        if o['cmd_valid']:
            assert pending is None
            if drive['cmd_ready']:
                token, addr, mask, data, write = command
                assert addr == 64 and mask in (2, 12, 15)
                if write:
                    assert mask == 15
                    storage[addr] = data
                    stats['stores'] += 1
                pending = token, cycle + 3, storage[addr]
                stalled = None
                stalls = 0
            else:
                stalled = command
                stalls += 1
        if drive.get('rsp_valid'):
            if cycle < pending[1]:
                assert not o['rsp_ready']
                stats['wrong_id'] += 1
            elif o['rsp_ready']:
                pending = None
        if o['retire']:
            row = ref.step()
            actual = [o['rd'], o['data']] if o['rd'] else None
            assert (o['pc'], o['insn'], o['next_pc'], o['trap'], actual) == (
                row['pc'], row['insn'], row['next_pc'], row['kind'] == 'trap', row['gpr']
            ), (cycle, row, o)
            if o['trap']:
                assert row['trap'] == 'load-misaligned'
                assert stats == dict(stores=2, wrong_id=12, redirect=1)
                assert storage[64] == 256
                assert pending is None and not sim.cycle()['reserved']
                return cycle + 1
    raise AssertionError(('timeout', o, stats))


def recovery(sim):
    sim.cycle(rst=1)
    cfu0, cfu1 = reg(0x200b, 5, 0, 0), reg(0x0200200b, 6, 0, 0)
    # Kill before the first offer, then exercise another device.
    assert sim.cycle(**pair(0, [cfu0]))['take0']
    killed = sim.cycle(flush=1)
    assert not killed['cmd_valid0']
    assert sim.cycle(**pair(0, [cfu1]))['take0']
    o = sim.cycle(cmd_ready1=0)
    assert o['cmd_valid1'] and not o['retire']
    o = sim.cycle(flush=1, cmd_ready1=0)
    assert o['irreversible'] and o['cmd_valid1']
    assert sim.cycle(respond1=0)['cmd_valid1']
    for _ in range(3):
        o = sim.cycle(respond1=0, freeze=1)
        assert not o['cmd_valid1'] and not o['retire']
    o = sim.cycle()
    assert o['retire'] and o['data'] == 1 and o['count1'] == 1
    assert sim.cycle(**pair(0, [cfu0]))['take0']
    assert sim.cycle(respond0=0)['cmd_valid0']
    o = sim.cycle(local_reset0=1, respond0=0)
    assert o['trap'] and o['count1'] == 1
    sim.cycle()
    assert sim.cycle(**pair(0, [cfu0]))['take0']
    o = sim.cycle()
    assert o['retire'] and o['data'] == 1 and o['count1'] == 1

    # An irreversibly offered load keeps its command despite flush.
    assert sim.cycle(**pair(0, [reg(0x2003, 1, 0, 0)]))['take0']
    load = sim.cycle(cmd_ready=0)
    assert load['cmd_valid']
    o = sim.cycle(flush=1, cmd_ready=1, rsp_valid=1, rsp_err=1, rsp_id=load['cmd_id'])
    assert o['cmd_valid'] and o['rsp_ready'] and not o['retire']
    o = sim.cycle()
    assert o['trap'] and o['rd'] == 0 and o['retire']


def nearest(sim):
    sim.cycle(rst=1)
    # Older A writes r7=5, B writes r7=0, C reads r7. Keep A stalled
    # until B owns a slot. Releasing A must not satisfy C prematurely.
    words = [addi(7, 0, 5), reg(0x02000033, 7, 0, 0), addi(8, 7, 3)]
    o = sim.cycle(**pair(0, words))
    assert o['take0'] and o['waw'] and not o['take1']
    o = sim.cycle(**pair(1, words), wb_ready=0)
    assert o['mul_issue'] and not o['take1']
    for _ in range(3):
        o = sim.cycle(**pair(2, words), freeze=1)
        assert o['reserved'] == 2 and not o['retire'] and not o['mul_done']
    o = sim.cycle(**pair(2, words))
    assert o['raw'] and o['data'] == 5 and o['retire'] and not o['take0']
    o = sim.cycle(**pair(2, words))
    assert o['raw'] and not o['take0'] and not o['mul_done']
    o = sim.cycle(**pair(2, words))
    assert o['mul_done'] and o['take0'] and o['bypassed'] and o['retire']
    o = sim.cycle()
    assert o['retire'] and o['rd'] == 8 and o['data'] == 3
    # An older illegal operation must prevent its same-pair younger write.
    o = sim.cycle(**pair(0, [0xffffffff, addi(9, 0, 42)]))
    assert o['take0'] and not o['take1']
    assert sim.cycle()['trap']
    assert sim.cycle()['reserved'] == 0


def collision(sim, params):
    # First store r3=41, then read r3 on the very edge of the write.
    # In a read-old configuration the memory data is zero. The value 42
    # requires explicit correction, even when execution bypass is disabled.
    sim.cycle(rst=1)
    words = [addi(3, 0, 41), addi(4, 3, 1)]
    if params['RF']:
        assert not sim.cycle(**pair(0, words))['take0']
    first = sim.cycle(**pair(0, words))
    assert first['take0'] and first['raw'] and not first['take1']
    if params['LATE']:
        for _ in range(2):
            o = sim.cycle(freeze=1)
            assert o['reserved'] == 1 and not o['retire']
        assert not sim.cycle()['retire']
    second = sim.cycle(**pair(1, words))
    assert second['retire'] and second['data'] == 41
    if params['RF']:
        assert not second['take0']
        second = sim.cycle(**pair(1, words))
    assert second['take0'] and second['bypassed']
    if params['LATE']:
        assert not sim.cycle()['retire']
    last = sim.cycle()
    assert last['retire'] and last['data'] == 42 and last['rd'] == 4

    # A flush with the multiplier frozen releases both reservations.
    words = [reg(0x02000033, 7, 3, 4), addi(8, 0, 1)]
    if params['RF']:
        assert not sim.cycle(**pair(0, words))['take0']
    issue = sim.cycle(**pair(0, words))
    assert issue['mul_issue'] and issue['take1'] == params['DUAL']
    o = sim.cycle(flush=1, freeze=1)
    assert not o['retire']
    for _ in range(params['LATENCY'] + 1):
        o = sim.cycle()
        assert not (o['reserved'] or o['mul_done'] or o['retire'])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sylc', default='sylc')
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--bindings-root', type=Path, default=LAB/'manual')
    parser.set_defaults(top='V11', source='cores/inorder/v11.syl')
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    summary = {}
    for name, params in (
        ('early', dict(RF=0, DUAL=True, LATE=False)),
        ('late', dict(RF=1, DUAL=True, LATE=True, ADD1=False)),
        ('single', dict(RF=1, DUAL=False, LATE=False, BYPASS=False)),
        ('swapped', dict(RF=0, DUAL=True, LATE=True, ADD0=False)),
    ):
        params['LATENCY'] = 3
        sim = Sim(args, params, name)
        try:
            if name == 'early':
                nearest(sim)
                recovery(sim)
            collision(sim, params)
            timing = memory(sim)
            mixed = run(sim, program(20261230)[:20], params, 20261230)
            summary[name] = dict(memory_cycles=timing, mixed=mixed)
            assert bool(mixed['take1']) == params['DUAL']
        finally:
            sim.close()
        folder = args.out.resolve()/name
        folder.mkdir(exist_ok=True)
        replay(sim, folder)
        print(name, summary[name], flush=True)
    for params, reason in [(['RF=2'], 'RF read latency'),
                           (['ADD0=false', 'ADD1=false', 'REQUIRE_ADD4=true'], 'requires ADD4')]:
        cmd = [args.sylc, 'sim', '--cycles', '1', '--package-root', str(args.bindings_root.resolve()),
               args.source, '--top', args.top]
        for p in params:
            cmd += ['--param', p]
        result = subprocess.run(cmd, cwd=LAB, capture_output=True, text=True)
        assert result.returncode and reason in result.stderr, result
        (args.out / (params[0]+'.log')).write_text(result.stderr)
    (args.out/'summary.json').write_text(json.dumps(summary, indent=2)+'\n')


if __name__ == '__main__':
    main()
