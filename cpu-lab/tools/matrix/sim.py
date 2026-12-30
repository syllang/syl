"""Drive cpu-ref interactively and independently sample the same edges in Icarus."""

import hashlib
import json
import select
import subprocess


def save(path, obj):
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + '\n')


def digest(data):
    return hashlib.sha256(data).hexdigest()


def command(folder, argv, **kwargs):
    with (folder / 'commands.jsonl').open('a') as log:
        print(json.dumps(list(map(str, argv))), file=log)
    result = subprocess.run(argv, cwd=folder, timeout=90, capture_output=True, text=True, **kwargs)
    with (folder / 'build.log').open('a') as log:
        log.write(result.stderr + result.stdout)
    if result.returncode:
        raise RuntimeError(f'{argv[0]} exited {result.returncode}: ' + result.stderr[-800:])
    return result.stdout


def number(bits):
    if set(bits) <= {'0', '1'}:
        return int(bits, 2)
    return bits.lower()


def check(condition, cause, *context):
    if not condition:
        raise AssertionError(cause, *context)


def known(cycle, pins, *keys):
    for key in keys:
        check(type(pins[key]) is int, 'unknown', cycle, key, pins[key])


def native(folder, compiler, args, driver):
    argv = [compiler, 'sim', *args, '--interactive']
    trace = []
    with ((folder / 'sim.log').open('w') as log, (folder / 'native.jsonl').open('x') as rows,
          subprocess.Popen(argv, cwd=folder, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                           stderr=log, text=True) as sim):
        def exchange(**request):
            if request:
                print(json.dumps(request), file=sim.stdin, flush=True)
            if not select.select([sim.stdout], [], [], 30)[0]:
                raise TimeoutError('cpu-ref timed out')
            line = sim.stdout.readline()
            check(line, 'cpu-ref exited', (folder / 'sim.log').read_text()[-800:])
            reply = json.loads(line)
            check(reply.get('ok', True), 'cpu-ref', reply)
            return reply

        try:
            hello = exchange()
            save(folder / 'interface.json', hello)
            check(hello['event'] == 'ready' and hello['schema_version'] == 1, 'protocol', hello)
            ports = hello['ports']
            outputs = [p['name'] for p in ports if p['direction'] == 'out']
            inputs = {p['name']: 0 for p in ports if p['direction'] == 'in' and not p['clock']}
            pins = next(driver)
            for cycle in range(1024):
                check(pins.keys() <= inputs.keys(), 'pin-name', pins.keys() - inputs.keys())
                drive = inputs | pins
                pre = exchange(op='step', drive={k: f'{v:b}' for k, v in drive.items()}, read=outputs)
                post = exchange(op='step', clocks=['clk'], read=outputs)
                row = dict(cycle=cycle, drive=drive)
                for phase, sample in [('pre', pre), ('post', post)]:
                    row[phase] = {k: number(sample['values'][k]) for k in outputs}
                trace.append(row)
                print(json.dumps(row), file=rows)
                try:
                    pins = driver.send(row)
                except StopIteration:
                    break
            else:
                raise TimeoutError('trace did not drain')
            exchange(op='close')
            check(sim.wait(timeout=5) == 0, 'cpu-ref close')
        finally:
            if sim.poll() is None:
                sim.kill()
    return ports, trace


def replay_sv(folder, top, ports, trace):
    bench = ['module bench;']
    inputs, outputs = [], []
    for p in ports:
        key = p['name']
        kind = 'reg' if p['direction'] == 'in' else 'wire'
        bench.append(f"{kind} [{p['width']-1}:0] {key};")
        if not p['clock']:
            (inputs if kind == 'reg' else outputs).append(key)
    bench += [f'{top} dut(.*);', 'initial begin clk=0;']
    show = '$display("S ' + ' '.join(['%b'] * len(outputs)) + '",' + ','.join(outputs) + ');'
    for row in trace:
        bench.extend(f"{key}={row['drive'][key]};" for key in inputs)
        bench += ['#1;', show, 'clk=1; #1;', show, 'clk=0; #1;']
    bench += ['$finish;', 'end', 'endmodule']
    (folder / 'bench.sv').write_text('\n'.join(bench) + '\n')
    command(folder, ['iverilog', '-g2012', '-s', 'bench', '-o', 'bench',
                     '-f', 'filelist.f', 'bench.sv'])
    lines = command(folder, ['vvp', 'bench']).splitlines()
    samples = [dict(zip(outputs, map(number, s.split()[1:]), strict=True))
               for s in lines if s.startswith('S ')]
    check(len(samples) == 2 * len(trace), 'incomplete-sv', len(samples))
    actual = []
    with (folder / 'sv.jsonl').open('x') as rows:
        for i, row in enumerate(trace):
            actual.append(dict(row, pre=samples[2*i], post=samples[2*i+1]))
            print(json.dumps(actual[-1]), file=rows)
    for expected, got in zip(trace, actual, strict=True):
        for phase in ('pre', 'post'):
            if expected['cycle'] == 0 and phase == 'pre':
                continue
            for key, value in expected[phase].items():
                check(value == got[phase][key], 'rtl-difference', got['cycle'], phase, key,
                      value, got[phase][key])
    return actual
