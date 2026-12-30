"""P0 directed and randomized retirement, replay and recovery checks."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import random
import shutil
import sys

LAB = Path(os.getenv("CPU_LAB", Path(__file__).resolve().parents[2])).resolve()
sys.path[:0] = [str(LAB), str(LAB / "tests"), str(LAB / "tools/matrix")]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from sim import native, command, check
from pin_test import checked_driver, check_row, replay_sv
from oracle import Machine, frames
import events


def image(seed):
    rng = random.Random(seed)
    # RAW, simultaneous RAW/WAW, false dependency, byte carries, freeze and
    # early independent completion. Include an r0 producer and both counters.
    words = [0x02800c01, 0x02801002, 0x001c0823, 0x00100464,
             0x0283fc05, 0x028004a5, 0x001c08a6, 0xfc0004a7,
             0xfc0084c8, 0x00102109, 0x02801c0a, 0x00102940,
             0xfc01082b, 0xfc01882c, 0xfc01082d, 0xfc01882e]
    for i in range(8):
        # A fresh link must survive recovery. Younger MUL and CFU are killed.
        words += [0x54001000, 0x001c0821, 0xfc010021, 0xfc018021, 0x0280042f]
        if i & 1:
            words += [0x50000c00, 0x001c0821, 0x02800421]
    for _ in range(96):
        op = rng.choice([0x00100000, 0x001c0000, 0xfc000000, 0x02800000])
        words.append(op | rng.randrange(32) | rng.randrange(32) << 5 |
                     rng.randrange(4096 if op == 0x02800000 else 32) << 10)
    words += [0x00100000 | (r << 5) | r for r in range(32)]
    return words


@checked_driver
def drive(words):
    yield dict(rst=1)
    pos = 0
    for cycle in range(1, 1024):
        pins = dict(advance=int(cycle % 5 != 0), cmd_ready0=int(cycle % 4 == 0),
                    cmd_ready1=1, respond0=int(cycle % 7 == 0), respond1=1)
        for lane in (0, 1):
            index = pos + lane
            if index < len(words):
                pins[f'valid{lane}'] = 1
                pins[f'pc{lane}'] = index * 4
                pins[f'insn{lane}'] = words[index]
        row = yield pins
        p = row['pre']
        if p['redirect']:
            pos = p['target'] // 4
        elif pos == len(words) and p['empty']:
            return
        else:
            pos += sum(pins.get(f'valid{i}', 0) == 1 and p[f'ready{i}'] == 1 for i in (0, 1))


def check_trace(trace, latency, rf):
    live, issued, finished = {}, {}, set()
    hits = Counter()
    order = 0
    redirect = None
    records = [events.frame(0, inputs=trace[0]['drive'])]
    for row in trace[1:]:
        check_row(row)
        t, p, pins = row['cycle'], row['pre'], row['drive']
        arch, debug = [], []
        check(bool(p['redirect']) == (redirect is not None), 'redirect timing', t)
        if p['redirect']:
            check(p['target'] == redirect, 'redirect target', t)
            check(not any(p[x] == 1 for x in ['ready0', 'ready1', 'issue', 'wb', 'commit0',
                                         'commit1', 'cmd_valid0', 'cmd_valid1']), 'flush leak', row)
            for tag in live:
                debug.append(events.debug(tag % 4, str(tag), 'cancel'))
                if tag in issued and tag not in finished:
                    hits['cancel_pending'] += 1
            live.clear()
            issued.clear()
            finished.clear()
            redirect = None
            hits['redirect'] += 1
        for i in (0, 1):
            if pins[f'valid{i}'] == 1 and p[f'ready{i}'] == 1:
                tag = p[f'token{i}']
                check(all(tag % 4 != old % 4 for old in live), 'slot busy', tag)
                live[tag] = pins[f'insn{i}']
                debug.append(events.debug(tag % 4, str(tag), 'accept'))
                hits['dual_dispatch'] += i
                hits['enqueue_wake'] += p['wake']
        if p['issue']:
            tag = p['issue_tag']
            check(tag in live and tag not in issued, 'issue ownership', row)
            issued[tag] = t
            check(p['issue_mul'] == (live[tag] & 0xffff8000 == 0x001c0000), 'mul decode', t)
            debug.append(events.debug(tag % 4, str(tag), 'issue'))
        if p['wb']:
            tag = p['wb_tag']
            check(tag in issued and tag not in finished, 'write ownership', row)
            finished.add(tag)
            hits['overtake'] += any(old < tag and old not in finished for old in live)
            w = live[tag]
            dest = w >> 26 == 21 or (w >> 26 != 20 and w & 31 != 0)
            check(p['wake'] == dest, 'wake', row)
            if w & 0xffff8000 == 0x001c0000:
                check(t - issued[tag] == latency, 'multiply latency', tag)
                hits['mul'] += 1
            debug.append(events.debug(tag % 4, str(tag), 'complete'))
        for i in (0, 1):
            if p[f'commit{i}']:
                tag = p[f'tag{i}']
                check(tag == min(live) and tag in finished and redirect is None, 'order', row)
                w = live.pop(tag)
                check(w == p[f'retire_insn{i}'], 'retired wrong generation', row)
                finished.remove(tag)
                del issued[tag]
                rd = p[f'rd{i}']
                npc = p[f'next_pc{i}']
                if w >> 26 in (20, 21):
                    redirect = npc
                arch.append(events.commit(0, order, str(tag), p[f'retire_pc{i}'], w, npc,
                                          gpr=[rd, p[f'data{i}']] if rd else None))
                order += 1
                hits['dual_commit'] += i
        records.append(events.frame(t, inputs=pins, arch=arch, debug=debug))
    check(not live and redirect is None, 'not drained', live)
    check(p['count0'] == p['count1'] == 2, 'CFU state', p)
    check(hits['redirect'] == 12 and hits['mul'] and hits['overtake'] and hits['dual_commit']
          and hits['dual_dispatch'] and hits['enqueue_wake'], 'missing coverage', hits)
    if latency >= 3:
        check(hits['cancel_pending'], 'no kill during execution', hits)
    return records, dict(hits, retired=order, cycles=len(trace), rf=rf)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--latency', type=int, choices=(1, 3, 6), default=3)
    ap.add_argument('--rf', type=int, choices=(0, 1), default=0)
    ap.add_argument('--out', type=Path, required=True)
    ap.add_argument('--top', default='P0')
    ap.add_argument('--root', type=Path, default=LAB / 'manual')
    ap.add_argument('--seed', type=int, default=20261230)
    a = ap.parse_args()
    out = a.out.resolve()
    out.mkdir(parents=True)
    for name in ('packages', 'extensions'):
        shutil.copytree(LAB / name, out / name)
    shutil.copytree(a.root / 'bindings', out / 'bindings')
    if (a.root / 'profiles').is_dir():
        shutil.copytree(a.root / 'profiles', out / 'profiles')
    (out / 'cores/ooo').mkdir(parents=True)
    shutil.copyfile(LAB / 'cores/ooo/base.syl', out / 'cores/ooo/base.syl')
    shutil.copyfile(LAB / 'cores/ooo/p0.syl', out / 'p0.syl')
    args = ['--package-root', '.', 'p0.syl', '--top', a.top,
            '--param', f'LATENCY={a.latency}', '--param', f'RF={a.rf}']
    compiler = os.getenv('SYLC', 'sylc')
    words = image(a.seed)
    (out / 'words.hex').write_text(''.join(f'{w:08x}\n' for w in words))
    ports, trace = native(out, compiler, args, drive(words))
    command(out, [compiler, 'emit', *args, '--out', 'core.sv'])
    (out / 'filelist.f').write_text('core.sv\n')
    rtl = replay_sv(out, a.top, ports, trace)
    header = dict(design=a.top, image='words.hex', seed=a.seed, tool=compiler,
                  config=dict(latency=a.latency, rf=a.rf))
    ref = out / 'reference.jsonl'
    events.write(ref, events.header(**header, model='Q'),
                 frames(Machine('la32r', words, fx=True), len(words) - 32))
    for backend, rows in [('native', trace), ('rtl', rtl)]:
        path = out / f'{backend}.events.jsonl'
        records, coverage = check_trace(rows, a.latency, a.rf)
        events.write(path, events.header(**header, model=backend), records)
        result = events.compare(ref, path, prefix=out / backend)
        check(result['ok'], backend, result)
    print(json.dumps(coverage, sort_keys=True))


if __name__ == '__main__':
    main()
