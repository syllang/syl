"""Exercise Syl and emitted RTL against the same pre-edge reference vectors."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))

from test_vectors import add_vectors, decode_vectors, div_vectors, pair_vectors

LAB = Path(__file__).resolve().parents[2]
SYLC = os.environ.get('SYLC', 'sylc')
COMBINATIONAL = ('Add4Pair', 'TestDecode')
SOURCES = {'TestDecode': 'tests/extensions/test_decode.syl',
           'TestPair': 'tests/extensions/test_pair.syl', 'FreezeDiv': 'extensions/fx.syl',
           'Add4Pair': 'extensions/add4_pair.syl'}


def invoke(cwd, *command, reject=None):
    result = subprocess.run(command, cwd=cwd, text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=90)
    if reject is None:
        if result.returncode == 0:
            return result.stdout
    elif result.returncode != 0 and reject in result.stdout:
        return result.stdout
    raise RuntimeError(f'{command} exited {result.returncode}, expected {reject!r}\n{result.stdout}')


def width(top, name):
    if name.startswith(('tag', 'out_tag', 'grant_tag', 'cmd_tag')):
        return 8 if top == 'FreezeDiv' else 2
    if name.startswith(('lhs', 'rhs', 'cmd_lhs', 'cmd_rhs', 'count', 'result', 'insn')):
        return 32
    return 1


def write_testbench(folder, top, rows):
    inputs = list(rows[0][0])
    outputs = sorted(set().union(*(y.keys() for _, y in rows)))
    clock = top not in COMBINATIONAL
    wires = ['module tb;']
    fields = []
    if clock:
        wires.append('reg clk = 0;')
    for kind, ports in [('reg', inputs), ('wire', outputs)]:
        for name in ports:
            w = width(top, name)
            wires.append(f'{kind} [{w-1}:0] {name};')
            if kind == 'wire':
                wires += [f'reg [{w-1}:0] exp_{name};', f'reg check_{name};']
                fields += ['check_'+name, 'exp_'+name]
            else:
                fields.append(name)

    def data(row):
        drive, expect = row
        bits = ''.join('x' if drive[k] == 'x' else f'{drive[k]:0{width(top,k)}b}' for k in inputs)
        for k in outputs:
            bits += str(int(k in expect)) + f'{expect.get(k,0):0{width(top,k)}b}'
        return bits

    vectors = list(map(data, rows))
    (folder/'test.mem').write_text('\n'.join(vectors) + '\n')
    ports = (['clk'] if clock else []) + inputs + outputs
    connections = ','.join(f'.{p}({p})' for p in ports)
    lines = wires + [f'{top} dut({connections});', f'reg [{len(vectors[0])-1}:0] vec [0:{len(rows)-1}];',
                     'integer i;', 'initial begin', '$dumpfile("rtl.vcd"); $dumpvars(0,dut);',
                     '$readmemb("test.mem",vec);', f'for (i=0; i<{len(rows)}; i=i+1) begin',
                     '{'+','.join(fields)+'} = vec[i]; #1;']
    for k in outputs:
        lines.append(f'if (check_{k} && {k} !== exp_{k}) '
                     f'$fatal(1,"edge=%0d {k} expected=%h got=%h",i,exp_{k},{k});')
    if clock:
        lines.append('clk = 1; #1; clk = 0; #1;')
    (folder/'test_tb.sv').write_text('\n'.join(lines + ['end', '$finish;', 'end', 'endmodule'])+'\n')


def arguments(top, params):
    args = [SOURCES[top], '--package-root', '.', '--top', top]
    for k, v in params.items():
        args.extend(['--param', f'{k}={str(v).lower()}'])
    return args


def run(root, folder, top, params, vectors, reject=None):
    folder.mkdir()
    args = arguments(top, params)
    rows = list(vectors)
    stimulus = []
    for drive, expect in rows:
        if expect:
            stimulus.append(dict(drive=drive, expect=expect, clocks=[]))
        if top not in COMBINATIONAL:
            stimulus.append(dict(drive=drive, clocks=['clk']))
    stim = folder/'test_stimulus.json'
    stim.write_text(json.dumps(stimulus))
    native_error = None
    if reject:
        native_error = 'unknown output ready0=x' if reject == 'ready0' else f'.{reject}: expected'
    native = invoke(root, SYLC, 'sim', *args, '--backend', 'cpu-ref', '--fail-on-x',
                    '--stimulus', stim, '--vcd', folder/'native.vcd',
                    reject=native_error)
    (folder/'native.log').write_text(native)
    invoke(root, SYLC, 'emit', *args, '--out', folder/'dut.sv',
           '--source-map', folder/'sources.json')
    write_testbench(folder, top, rows)
    invoke(folder, 'iverilog', '-g2012', '-s', 'tb', '-o', 'test.vvp', 'dut.sv', 'test_tb.sv')
    rtl = invoke(folder, 'vvp', 'test.vvp', reject=None if not reject else f' {reject} expected=')
    (folder/'rtl.log').write_text(rtl)
    if reject == 'ready0' and 'edge=2 ready0 expected=0 got=x' not in rtl:
        raise AssertionError(f'expected unknown on sampled valid: {rtl}')
    if reject and reject != 'ready0':
        step = int(re.search(r'step (\d+),', native).group(1))
        edge = step if top in COMBINATIONAL else (step + 1) // 2
        if f'edge={edge} ' not in rtl:
            raise AssertionError(f'divergent first mismatch: {native}\n{rtl}')
    print(folder.name, f'{len(rows)} vectors', f'caught {reject}' if reject else 'passed', flush=True)


def synthesize(root, folder):
    def mapped(top, name, **params):
        dest = folder/('synth_'+name)
        invoke(root, SYLC, 'synth', *arguments(top, params), '--out-dir', dest)
        resources = json.loads((dest/'report.json').read_text())['synthesis']['resources']
        print(name, resources)
        return resources['lut']

    costs = {}
    for a, b in [(True, True), (True, False), (False, True), (False, False)]:
        costs[a, b] = mapped('Add4Pair', f'add{int(a)}{int(b)}', LANE0=a, LANE1=b, REQUIRED=False)
    if costs[False, False] or not all(0 < costs[key] < costs[True, True]
                                      for key in ((False, True), (True, False))):
        raise AssertionError(f'unexpected logic remaining or missing: {costs}')
    mapped('FreezeDiv', 'divide', T=32)
    mapped('TestPair', 'pair')


def run_all(folder, seed, synth):
    root = folder/'src'
    for src in [*sorted((LAB/'extensions').glob('*.syl')), LAB/SOURCES['TestPair'], LAB/SOURCES['TestDecode']]:
        dest = root/src.relative_to(LAB)
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(src, dest)
    run(root, folder/'decode', 'TestDecode', {}, decode_vectors(seed))
    for lanes in [(True, True), (True, False), (False, True), (False, False), (True, True)]:
        name = 'add'+str(int(lanes[0]))+str(int(lanes[1]))
        if (folder/name).exists():
            name += '_reinstalled'
        params = dict(LANE0=lanes[0], LANE1=lanes[1], REQUIRED=any(lanes))
        run(root, folder/name, 'Add4Pair', params, add_vectors(lanes, seed))
    for params, message in [(dict(LANE0=False, LANE1=False), 'ADD4 is required'),
                            (dict(XLEN=64), 'ADD4 requires XLEN=32')]:
        error = invoke(root, SYLC, 'sim', *arguments('Add4Pair', params), reject=message)
        (folder/(next(iter(params))+'.log')).write_text(error)
        print('rejected', params)
    run(root, folder/'divide', 'FreezeDiv', dict(T=8), div_vectors(seed))
    run(root, folder/'pair', 'TestPair', {}, pair_vectors(seed))

    unknown = list(pair_vectors(seed))[:3]
    unknown[1][0]['valid0'] = 'x'
    # After sampling unknown valid, reject unknown readiness on the next cycle.
    unknown[2][1].clear()
    unknown[2][1]['ready0'] = 0
    run(root, folder/'unknown', 'TestPair', {}, unknown, 'ready0')
    if synth:
        synthesize(root, folder)

    # Mutate actual Syl, then require BOTH engines to fail on the designated port.
    mutants = [
        ('carry', 'zext<32>(lhs[7:0] + rhs[7:0])', '(lhs + rhs)', 'result0'),
        ('skip_freeze', 'and advance and not kill', 'and not kill', 'out_valid'),
        ('permit', '(promised or permit)', '(promised or occupied)', 'cmd_valid0'),
        ('repeat', 'not (abort or sent)', 'not abort', 'cmd_valid1'),
        ('retract', 'and (promised or permit)', 'and permit', 'cmd_valid1'),
        ('payload', 'cmd_lhs := a', 'cmd_lhs := lhs', 'cmd_lhs0'),
        ('cancel', '(kill or local_reset) and not promised', 'local_reset and not promised', 'cmd_valid0'),
        ('consume', 'command and not previous', 'command', 'consume1'),
        ('cross', 'local_reset: local_reset0', 'local_reset: local_reset1', 'drained0'),
        ('eat_reply', '(sent or send) and respond', 'sent and respond', 'out_valid1'),
        ('discard', 'local_reset or draining', 'local_reset', 'drained0'),
        ('stale', 'grant and (grant_tag eq owner)', 'grant', 'cmd_valid0'),
    ]
    for name, old, new, field in mutants:
        target = {'cross': SOURCES['TestPair'], 'stale': 'extensions/tagged_cfu.syl',
                  'consume': 'extensions/tagged_cfu.syl'}.get(
            name, 'extensions/fx.syl')
        path = root/target
        original = path.read_text()
        if original.count(old) != 1:
            raise RuntimeError(f'bad mutation point {old}')
        path.write_text(original.replace(old, new))
        try:
            if name == 'carry':
                run(root, folder/name, 'Add4Pair', {}, add_vectors((True, True), seed), field)
            elif name == 'skip_freeze':
                run(root, folder/name, 'FreezeDiv', dict(T=8), div_vectors(seed), field)
            else:
                run(root, folder/name, 'TestPair', {}, pair_vectors(seed), field)
        finally:
            path.write_text(original)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--out', type=Path, help='new output directory to retain both VCDs and fixtures')
    parser.add_argument('--seed', type=int, default=20261230)
    parser.add_argument('--synth', action='store_true', help='check generic LUT mapping with Yosys')
    args = parser.parse_args()
    if args.out:
        args.out.mkdir(parents=True)
        run_all(args.out.resolve(), args.seed, args.synth)
    else:
        with tempfile.TemporaryDirectory() as tmp:
            run_all(Path(tmp).resolve(), args.seed, args.synth)
