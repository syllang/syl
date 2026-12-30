"""Replay Yosys witnesses at both simulation boundaries and score independently."""
import json
import random
import subprocess

IN = dict(rst=1, local_reset=1, enqueue=1, store=1, id=2, data=4, grant=1,
          ticket=2, flush=1, cmd_ready=1, rsp_valid=1, rsp_id=2, rsp_data=4,
          wb_ready=1, ack_ready=1)
OUT = dict(ready=1, cmd_valid=1, write=1, cmd_id=2, cmd_data=4, rsp_ready=1,
           load_busy=1, store_busy=1, load_id=2, store_id=2, load_grant=1,
           store_grant=1, drained=1, wb=1, value=4, ack=1)


def witness(path, inputs=IN):
    trace = json.loads(path.read_bytes())
    for i, step in enumerate(trace['steps']):
        bits = step['bits'][::-1]
        pos = 0
        drive = {'rst': str(int(i == 0))}
        for signal in trace['signals']:
            if i and signal['init_only']:
                continue
            width = signal['width']
            if not signal['init_only'] and signal['path'] != ['\\clk']:
                name = signal['path'][0].removeprefix('\\')
                if len(signal['path']) != 1 or signal['offset'] or inputs[name] != width:
                    raise ValueError(signal)
                drive[name] = bits[pos:pos+width][::-1]
            pos += width
        if pos != len(bits) or drive.keys() != inputs.keys():
            raise ValueError('incomplete witness inputs')
        yield drive


def bits(value, width):
    return value if isinstance(value, str) else f'{int(value):0{width}b}'


def drive(**kwargs):
    return {k: bits(kwargs.get(k, 0), w) for k, w in IN.items()}


def random_inputs(seed):
    rng = random.Random(seed)
    yield drive(rst=1)
    for _ in range(512):
        row = {k: rng.getrandbits(w) for k, w in IN.items()}
        row.update(rst=0, flush=rng.randrange(12) == 0, local_reset=rng.randrange(24) == 0)
        if not row['enqueue']:
            row['data'] = 'xxxx'
        if not row['rsp_valid']:
            row['rsp_data'] = 'xxxx'
        yield drive(**row)


def score(rows):
    slots = {}
    for d in rows:
        for edge in ['before', 'after']:
            if d['rst'] == '1':
                slots.clear()
                yield {} if edge == 'before' else {name: '0' * w for name, w in OUT.items()}
                continue
            stop = '1' in (d['flush'], d['local_reset'])
            index = int(d['store'])
            by_id = {slot['id']: key for key, slot in slots.items()}
            expected = dict(ready=not stop and index not in slots and d['id'] not in by_id,
                            load_busy=0 in slots, store_busy=1 in slots,
                            load_grant=0, store_grant=0, cmd_valid=0, rsp_ready=0,
                            drained=0, wb=0, ack=0)
            command = next((i for i, s in slots.items() if s['phase'] == 'hold'), None)
            if command is None and not stop and d['grant'] == '1':
                key = by_id.get(d['ticket'])
                if key is not None and slots[key]['phase'] == 'queued':
                    command = key
                    expected[['load_grant', 'store_grant'][key]] = 1
            if command is not None:
                s = slots[command]
                expected.update(cmd_valid=1, write=command, cmd_id=s['id'], cmd_data=s['data'])
            future = {}
            for key, slot in slots.items():
                expected[['load_id', 'store_id'][key]] = slot['id']
                state = slot['phase']
                dead = slot['dead'] or (stop and key == 0)
                if state == 'queued' and stop:
                    continue
                if state == 'done':
                    if dead:
                        continue
                    expected[['wb', 'ack'][key]] = 1
                    if not key:
                        expected['value'] = slot['value']
                    if d[['wb_ready', 'ack_ready'][key]] == '1':
                        continue
                if key == command:
                    state = 'sent' if d['cmd_ready'] == '1' else 'hold'
                if state == 'sent' and d['rsp_id'] == slot['id']:
                    expected['rsp_ready'] = 1
                    if d['rsp_valid'] == '1':
                        if dead:
                            expected['drained'] = 1
                            continue
                        state = 'done'
                        slot = dict(slot, value=d['rsp_data'])
                future[key] = dict(slot, phase=state, dead=dead)
            yield {name: bits(v, OUT[name]) for name, v in expected.items()}
            if edge == 'before':
                if expected['ready'] and d['enqueue'] == '1':
                    future[index] = dict(phase='queued', id=d['id'], data=d['data'], dead=False)
                slots = future


def simulate(work, sylc, rows, inputs=IN, outputs=OUT, source='formal/pair.syl',
             top='EffectPair', params=()):
    commands = []
    with (work / 'inputs.txt').open('w') as f:
        for row in rows:
            commands += [{'op': 'step', 'drive': row, 'read': list(outputs)},
                         {'op': 'step', 'clocks': ['clk'], 'read': list(outputs)}]
            print(''.join(row[k] for k in inputs), file=f)
    requests = ''.join(json.dumps(c) + '\n' for c in commands)
    (work / 'requests.jsonl').write_text(requests)
    with (work / 'native.jsonl').open('w') as f:
        subprocess.run([sylc, '--package-root', '.', 'sim', source,
                        '--top', top, *params, '--interactive'], cwd=work, text=True,
                       input=requests, stdout=f, timeout=60, check=True)
    native = [json.loads(line)['values']
              for line in (work / 'native.jsonl').read_text().splitlines()[1:]]
    signals = '\n'.join(f'    {kind} [{w-1}:0] {name};'
                        for kind, widths in [('reg', inputs), ('wire', outputs)]
                        for name, w in widths.items())
    bench = f"""module Replay;
    reg clk = 0;
    integer fd;
    reg [{sum(inputs.values())-1}:0] stimulus;
{signals}
    {top} dut(.*);
    initial begin
        fd = $fopen("inputs.txt", "r");
        $dumpfile("replay.vcd");
        $dumpvars(0, Replay);
        while ($fscanf(fd, "%b", stimulus) == 1) begin
            {{{",".join(inputs)}}} = stimulus;
            #1; $display("pins %b", {{{','.join(outputs)}}});
            clk = 1;
            #1; $display("pins %b", {{{','.join(outputs)}}});
            clk = 0;
        end
    end
endmodule
"""
    (work / 'replay_test.sv').write_text(bench)
    subprocess.run(['iverilog', '-g2012', '-s', 'Replay', '-o', 'rtl.vvp',
                    'dut.sv', 'replay_test.sv'], cwd=work, check=True, timeout=30)
    with (work / 'rtl.log').open('w') as f:
        subprocess.run(['vvp', 'rtl.vvp'], cwd=work, stdout=f, check=True, timeout=30)
    rtl = []
    for line in (work / 'rtl.log').read_text().splitlines():
        if line.startswith('pins '):
            packed = line[5:]
            pins = {}
            for name, w in outputs.items():
                pins[name], packed = packed[:w], packed[w:]
            rtl.append(pins)
    return native, rtl


def replay(work, sylc, fault, seed):
    mode = 'bmc' if fault else 'cover'
    rows = []
    sources = {}
    for path in sorted((work / mode / 'engine_0').glob('trace*.yw')):
        sources[path.name] = len(rows)
        rows += list(witness(path))
    if not rows:
        raise ValueError('missing solver trace')
    if not fault:
        sources['random'] = len(rows)
        rows.extend(random_inputs(seed))
        sources['x_payload'] = len(rows)
        rows.extend([drive(rst=1), drive(enqueue=1, data='1x01'), drive(grant=1)])
    native, rtl = simulate(work, sylc, rows)
    mismatch = None
    poison = None
    with (work / 'samples.jsonl').open('w') as f:
        for i, (ref, n, r) in enumerate(zip(score(rows), native, rtl, strict=True)):
            where = {'edge': i // 2, 'phase': ['before', 'after'][i % 2]}
            print(json.dumps(dict(where, input=rows[i//2], expected=ref, native=n, rtl=r)), file=f)
            if i and n != r:
                raise ValueError(f'{where} native {n} vs RTL {r}')
            for name, expected in ref.items():
                observed = n[name]
                if set(observed) - set('01'):
                    if name != 'cmd_data' or i//2 != sources.get('x_payload', -4) + 2:
                        raise ValueError(f'unexpected X/Z at {where}: {name}={observed}')
                    poison = dict(where, name=name, observed=observed)
                if observed != expected and not mismatch:
                    mismatch = dict(where, name=name, expected=expected, observed=observed)
    if bool(mismatch) != fault or bool(poison) == fault:
        raise ValueError(f'{work} mismatch={mismatch}, poison={poison}')
    return dict(edges=len(rows), sources=sources, seed=None if fault else seed,
                first_mismatch=mismatch, rejected_x=poison)


def unit_replay(work, sylc, seed, latency):
    from oracle import Cfu, Mul

    if latency:
        top = 'KillableMulLo'
        source = 'packages/mul/killable_mul_lo.syl'
        params = ['--param', 'WIDTH=32', '--param', f'LATENCY={latency}']
        inputs = dict(rst=1, req_valid=1, req_lhs=32, req_rhs=32, req_token=32,
                      rsp_ready=1, kill_valid=1, kill_token=32, stall=1, flush=1)
        outputs = dict(req_ready=1, rsp_valid=1, rsp_value=32, rsp_token=32)
        drain = dict(rsp_ready=1)
    else:
        top = 'CountCfu'
        source = 'extensions/fx.syl'
        params = ['--param', 'T=2']
        inputs = dict(rst=1, valid=1, tag=2, lhs=32, rhs=32, kill=1, permit=1,
                      local_reset=1, cmd_ready=1, respond=1, out_ready=1)
        outputs = dict(ready=1, busy=1, out_valid=1, out_tag=2, result=32,
                       cmd_valid=1, cmd_tag=2, cmd_lhs=32, cmd_rhs=32, count=32, drained=1)
        drain = dict(permit=1, cmd_ready=1, respond=1, out_ready=1)

    def pack(values):
        return {k: bits(values.get(k, 0), w) for k, w in inputs.items()}

    padding = [pack(drain)] * ((latency or 1) + 2)
    rows = []
    sources = {}
    for path in sorted((work / 'cover/engine_0').glob('trace*.yw')):
        sources[path.name] = len(rows)
        rows.extend(witness(path, inputs))
        rows.extend(padding)
    if not rows:
        raise ValueError('no unit cover witnesses')
    sources['random'] = len(rows)
    rows.append(pack({'rst': 1}))
    rng = random.Random(seed)
    for i in range(512):
        d = {k: rng.getrandbits(w) for k, w in inputs.items()}
        d.update(rst=0)
        if latency:
            d.update(req_token=i, kill_token=max(0, i-rng.randrange(1, latency+4)),
                     flush=rng.randrange(32) == 0)
        else:
            d.update(kill=rng.randrange(8) == 0, local_reset=rng.randrange(24) == 0)
        rows.append(pack(d))
    rows.extend(padding)

    native, rtl = simulate(work, sylc, rows, inputs, outputs, source, top, params)
    model = None
    with (work / 'samples.jsonl').open('w') as f:
        for i, (n, r) in enumerate(zip(native, rtl, strict=True)):
            d = rows[i//2]
            print(json.dumps(dict(edge=i//2, phase=['before', 'after'][i%2], input=d,
                                  native=n, rtl=r)), file=f)
            if i and n != r:
                raise ValueError(f'{i//2} native {n} vs RTL {r}')
            if i and any(set(b) - set('01') for b in n.values()):
                raise ValueError(f'{i//2} X/Z in {n}')
            if i % 2:
                continue
            if d['rst'] == '1':
                if model is not None:
                    model.finish()
                model = Mul(latency) if latency else Cfu()
            else:
                model.sample(**{k: int(v, 2) for k, v in (d | n).items() if k != 'busy'})
    if len(native) != 2 * len(rows):
        raise ValueError('missing samples')
    model.finish()
    return dict(edges=len(rows), sources=sources, seed=seed, oracle=type(model).__name__)
