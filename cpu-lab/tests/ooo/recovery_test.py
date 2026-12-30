"""Run W3 P with a deliberately tiny generation and a delayed, killed bus read."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import shutil
import sys

LAB = Path(os.getenv("CPU_LAB", Path(__file__).resolve().parents[2])).resolve()
sys.path[:0] = [str(LAB), str(LAB / "tests"), str(LAB / "tools/matrix")]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from sim import native, command, check
from pin_test import checked_driver, check_row, replay_sv
from oracle import Machine


def program():
    # Younger memory operations cannot lock the port behind outstanding MMIO
    # while an older ADDI still needs it. The first BL kills a long-latency load.
    words = [0xfc008004, 0x02800485, 0x28bff007, 0x28801008,
             0x02800000, 0x02800000, 0x001c0000, 0x54001000, 0x28810001, 0xfc010001, 0x29bff001]
    # WAW and RAWs reuse the load's slot and numeric identity repeatedly.
    words += [0x02800421, 0x02800422, 0x001c0823, 0x00100863] * 8
    # A reset on a stalled CFU command must not delete its response.
    words += [0xfc01002a, 0xfc01804b, 0x0283fc0c,
              0x2980200c, 0x29002402, 0x2880200d, 0x2a00240e,
              0x54001000, 0x29bff001, 0xfc018001, 0xfc010001,
              0x0280042f, 0x001009e0, 0x29800002, 0x28800010,
              0x28800411, 0xfc010012, 0x29800001]
    return words


@checked_driver
def stimulus(words):
    yield dict(rst=1)
    index = 0
    memory = {}
    reply_at = reset_at = None
    reply = 0
    halted = False
    for t in range(1, 1024):
        pins = dict(advance=1, cmd_ready1=1, respond1=1, cmd_ready=int(t % 3 != 0),
                    local_reset0=int(reset_at == t), rsp_valid=int(t == reply_at), rsp_data=reply)
        if reset_at is not None:
            pins.update(cmd_ready0=int(t > reset_at + 1), respond0=int(t > reset_at + 3))
        for i in range(2):
            if not halted and index + i < len(words):
                pins[f'valid{i}'] = 1
                pins[f'pc{i}'] = (index + i) * 4
                pins[f'insn{i}'] = words[index + i]
        row = yield pins
        p = row['pre']
        halted |= bool(p['trap'])
        if p['cmd_valid0'] and reset_at is None:
            reset_at = t + 1
        if t == reply_at:
            check(p['rsp_ready'], 'unclaimed response', t)
            reply_at = None
        if p['cmd_valid'] and pins['cmd_ready']:
            check(reply_at is None, 'second command before reply', t)
            addr = p['cmd_addr']
            if p['cmd_write']:
                for lane in range(4):
                    if (p['cmd_mask'] >> lane) & 1:
                        memory[addr + lane] = (p['cmd_data'] >> (8 * lane)) & 255
            reply = sum(memory.get(addr + i, 0) << (8 * i) for i in range(4))
            if addr == 64:
                reply = 0xbad0c0de
            reply_at = t + (64 if addr == 64 else 5)
        if p['redirect']:
            index = p['target'] // 4
        elif halted and p['empty']:
            check(reply_at is None, 'premature empty')
            return
        else:
            index += sum(pins.get(f'valid{i}', 0) and p[f'ready{i}'] for i in (0, 1))


def beat(store):
    address, mask, data = store
    lane = address % 4
    return (address - lane, mask << lane, data << (8 * lane))


def verify(rows, words):
    oracle = Machine('la32r', words, fx=True)
    coverage = Counter()
    outstanding = {}
    pending = []
    accepted = None
    redirect = None
    stalled = None
    serial = 0
    for row in rows[1:]:
        check_row(row)
        p, pins, t = row['pre'], row['drive'], row['cycle']
        check(bool(p['redirect']) == (redirect is not None), 'redirect timing', t)
        if p['redirect']:
            check(redirect == p['target'] and not any(p[k] == 1 for k in
                  ('ready0', 'ready1', 'issue', 'wb', 'wake', 'commit0', 'commit1', 'consumed')),
                  'recovery leak', row)
            coverage['cancel'] += len(outstanding)
            outstanding.clear()
            redirect = None
        for i in (0, 1):
            if pins[f'valid{i}'] and p[f'ready{i}']:
                tag = p[f'token{i}']
                check(tag == serial % 8 and tag not in outstanding, 'unexpected token', t)
                outstanding[tag] = [pins[f'pc{i}'], None, None]
                serial += 1
                coverage['wrap'] += serial % 8 == 0
                coverage['enqueue_wake'] += p['wake']
        if p['issue']:
            token = outstanding[p['issue_tag']]
            check(token[1] is None, 'duplicate issue', t)
            token[1] = t
        if p['wb']:
            token = outstanding[p['wb_tag']]
            check(token[1] is not None and token[2] is None, 'duplicate completion', t)
            token[2] = t
            check(p['wb_value'] != 0xbad0c0de, 'stale data', row)
            if words[token[0] // 4] & 0xffff8000 == 0x001c0000:
                check(t == token[1] + 3, 'incorrect mul latency', t)
        if p['drained']:
            check(accepted is not None and serial - accepted >= 16, 'insufficient identity reuse')
            coverage['accepts_during_killed_read'] = serial - accepted
            accepted = None
        if p['consumed']:
            coverage['grant'] += 1
        for i in (0, 1):
            if not p[f'commit{i}']:
                continue
            expected = oracle.step()
            pc = p[f'retire_pc{i}']
            entry = outstanding.pop(p[f'tag{i}'])
            check(pc == expected['pc'] == entry[0] and entry[2] is not None and
                  p[f'retire_insn{i}'] == expected['insn'], 'order', row, expected)
            rd = p[f'rd{i}']
            check(([rd, p[f'data{i}']] if rd else None) == expected['gpr'], 'gpr', row, expected)
            check(bool(expected['trap']) == bool(p['trap']) and
                  bool(expected['store']) == bool(i == 0 and p['store0']), 'effects', row, expected)
            if expected['store']:
                effects = beat(expected['store'])
                check((p['store_addr'], p['store_mask'], p['store_data']) == effects, 'store beat')
                pending.append(effects)
            if expected['trap']:
                check(expected['trap'] == 'load-misaligned' and not p['commit1'], 'trap order')
                redirect = 0
                coverage['trap'] += 1
            else:
                check(p[f'next_pc{i}'] == expected['next_pc'], 'next pc', t)
                if expected['next_pc'] != pc + 4:
                    redirect = expected['next_pc']
                    coverage['branch'] += 1
            coverage['dual_commit'] += i
            coverage['retired'] += 1
        cmd = tuple(p[k] for k in ['cmd_write', 'cmd_addr', 'cmd_mask', 'cmd_data'])
        check(stalled is None or (p['cmd_valid'] and cmd == stalled), 'command instability', t)
        stalled = cmd if p['cmd_valid'] and not pins['cmd_ready'] else None
        if p['cmd_valid'] and pins['cmd_ready']:
            if p['cmd_write']:
                check(pending and cmd[1:] == pending.pop(0), 'speculative or duplicate store', row)
                coverage['store'] += 1
            elif p['cmd_addr'] == 64:
                accepted = serial
            elif p['cmd_addr'] & (1 << 31):
                coverage['mmio'] += 1
        coverage['reset_stalled'] += pins['local_reset0'] and p['cmd_valid0'] and not pins['cmd_ready0']
    check(not outstanding and not pending and accepted is None and p['empty'], 'drain')
    check(p['count0'] == 0 and p['count1'] == 1, 'local reset isolation')
    for key, value in dict(grant=4, store=3, branch=2, mmio=1, trap=1, reset_stalled=1).items():
        check(coverage[key] == value, key, coverage)
    for key in ('wrap', 'enqueue_wake', 'accepts_during_killed_read', 'dual_commit'):
        check(coverage[key], key, coverage)
    return dict(coverage, cycles=len(rows))


def replay(words, driver, checker):
    parser = argparse.ArgumentParser()
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--rf', type=int, choices=(0, 1), default=0)
    parser.add_argument('--root', type=Path, default=LAB / 'manual')
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    for source in ['packages', 'extensions', 'cores/ooo', 'cores/lsu']:
        shutil.copytree(LAB / source, out / source)
    shutil.copytree(args.root / 'bindings', out / 'bindings')
    if (args.root / 'profiles').is_dir():
        shutil.copytree(args.root / 'profiles', out / 'profiles')
    options = ['--package-root', '.', 'cores/ooo/p.syl', '--top', 'P',
               '--param', 'GEN_BITS=1', '--param', f'RF={args.rf}', '--param', 'LATENCY=3']
    compiler = os.getenv('SYLC', 'sylc')
    (out / 'words.hex').write_text(''.join(f'{w:08x}\n' for w in words))
    ports, rows = native(out, compiler, options, driver(words))
    print('cpu-ref', json.dumps(checker(rows, words), sort_keys=True), flush=True)
    command(out, [compiler, 'emit', *options, '--out', 'core.sv'])
    (out / 'filelist.f').write_text('core.sv\n')
    rtl = replay_sv(out, 'P', ports, rows)
    print('Icarus', json.dumps(checker(rtl, words), sort_keys=True))


if __name__ == '__main__':
    replay(program(), stimulus, verify)
