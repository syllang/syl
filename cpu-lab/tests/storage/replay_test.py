"""One bit-exact transcript per configuration, shared by Syl and emitted RTL."""
import json
import os
import re
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
SRC = LAB / 'packages/storage'
SYLC = os.environ.get('SYLC', 'sylc')


def bits(n, width):
    if not 0 <= n < 1 << width:
        raise ValueError((n, width))
    return f'{n:0{width}b}'


def packed(values, width):
    return ''.join(bits(v, width) for v in reversed(values))


def run(*args, reject=None):
    proc = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if reject is not None:
        if reject in proc.stdout and proc.returncode:
            return proc.stdout
    elif not proc.returncode:
        return proc.stdout
    raise RuntimeError(f'{args} returned {proc.returncode}\n{proc.stdout[-2500:]}')


def replay(source, top, frames, params=None, *, macro=None, extra=(), synth=False, failures=()):
    params = params or {}
    name = top + ''.join(f'_{k}{v}' for k, v in params.items())
    print(name, len(frames), 'edges', flush=True)
    args = [SRC / source, '--top', top, '--package-root', LAB]
    for key, value in params.items():
        args.extend(['--param', f'{key}={str(value).lower()}'])
    steps = []
    bench = ['module StorageTest;', 'reg clk = 0;']
    drive, _, outputs = frames[0]
    for kind, pins in [('reg', drive), ('wire', outputs)]:
        for key, value in pins.items():
            bench.append(f'{kind} [{len(value)-1}:0] {key};')
    bench.extend([f'{top} dut(.*);', 'initial begin'])

    def assign(inputs):
        if inputs.keys() != drive.keys():
            raise ValueError(inputs)
        for key, value in inputs.items():
            if len(value) != len(drive[key]):
                raise ValueError((key, value))
            bench.append(f"{key} = {len(value)}'b{value};")
        bench.append('#2;')

    def check(index, expected, side):
        for key, value in expected.items():
            if len(value) != len(outputs[key]):
                raise ValueError((key, value))
            bench.append(f"""if ({key} !== {len(value)}'b{value})
                $fatal(1, "cycle {index} {side} {key} expected {value}, got %b", {key});""")

    for i, (inputs, before, after) in enumerate(frames):
        assign(inputs)
        if before:
            steps.append(dict(drive=inputs, expect=before))
            check(i, before, 'pre')
            steps.append(dict(clocks=['clk'], expect=after))
        else:
            steps.append(dict(drive=inputs, clocks=['clk'], expect=after))
        bench.append('clk = 1; #2;')
        check(i, after, 'post')
        bench.append('clk = 0; #2;')
    for inputs, _ in failures:
        assign(inputs)
        bench.append('clk = 1; #2; clk = 0; #2;')
    bench.extend(['$display("completed"); $finish;', 'end', 'endmodule'])
    Path('bench_test.sv').write_text('\n'.join(bench) + '\n')
    Path('steps_test.json').write_text(json.dumps(steps))
    run(SYLC, 'emit', *args, '--out', 'design_test.sv')
    run('iverilog', '-g2012', '-s', 'StorageTest', '-o', 'sim_test.vvp',
        'design_test.sv', *extra, 'bench_test.sv')
    result = run('vvp', 'sim_test.vvp')
    actual = [line.split(': ')[-1] for line in result.splitlines() if line.startswith('ERROR:')]
    if actual != [message for _, message in failures] or 'completed' not in result:
        raise RuntimeError(result[-2000:])
    native = [SYLC, 'sim', *args, '--stimulus', 'steps_test.json', '--fail-on-x']
    if macro:
        native.extend(['--extern-model', macro])
    run(*native)
    for inputs, message in failures:
        Path('steps_test.json').write_text(json.dumps([steps[0], dict(drive=inputs, clocks=['clk'])]))
        run(*native, reject=message)
    print('  native + Icarus passed, expected failures', len(failures), flush=True)
    if synth:
        script = (f"read_verilog -sv -DSYNTHESIS design_test.sv {' '.join(map(str, extra))}; "
                  f"hierarchy -check -top {top}; proc; flatten; tribuf -logic; "
                  f"synth_xilinx -family xc7 -top {top} -noiopad -noclkbuf; check -assert; stat")
        log = run('yosys', '-Q', '-p', script)
        Path(f'{name}_test.log').write_text(log)
        summary = re.findall(r'Estimated number of LCs:\s*(\d+)', log)
        cells = re.findall(r'^\s+(\d+)\s+((?:FD|RAM|LUT|MUXF)\w+)$',
                           log.split('Printing statistics.')[-1], re.M)
        if not summary or not cells:
            raise RuntimeError(log[-1000:])
        print('  xc7 LC', summary[-1], *[f'{cell}={n}' for n, cell in cells], flush=True)
