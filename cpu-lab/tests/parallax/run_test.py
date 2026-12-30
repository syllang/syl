"""Run generated RTL against an independent interpreter and pinned limi."""

import argparse
import json
import random
import struct
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from native_test import replay
from sll_test import rerun
from vm_test import BASE, OPS, RR, SHIFT, IMM, UPPER, MEM, BR, Machine, Step, decode

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
PROFILES = {'rtl': (8, 8), 'scala': (32, 16)}


def check(condition, *context):
    if not condition:
        raise ValueError(context)


def run(cmd, work, log):
    with (work / log).open('w') as f:
        subprocess.run(cmd, cwd=work, stdout=f, stderr=subprocess.STDOUT, check=True, timeout=180)


def instruction(name, rd=0, rj=0, k=0):
    return OPS[name] | rd | rj << 5 | (k & 4095) << 10


def jump(name, delta):
    return OPS[name] | (delta & 65535) << 10 | (delta >> 16 & 1023)


def program(seed, length):
    rng = random.Random(seed)
    # r30 is a data pointer outside the text. Keep r31 as an indirect target.
    words = [OPS['lu12i.w'] | 0x80004 << 5 | 30]
    words.extend(instruction('addi.w', i, 0, rng.randint(-2048, 2047)) for i in range(1, 30))
    words.extend([instruction('addi.w', 1, 0, -1), instruction('addi.w', 2, 0, 2)])
    for op in RR | SHIFT | IMM:
        words.append(instruction(op, 3, 1, 2 if op in RR else 31 if op in SHIFT else -1))
    for op in ['st.w', 'st.h', 'st.b', 'ld.b', 'ld.bu', 'ld.h', 'ld.hu', 'ld.w']:
        words.append(instruction(op, 1 if op.startswith('st') else 3, 30, 0))
    for op in BR:
        for left, right in [(1, 2), (2, 1), (2, 2)]:
            words.extend([instruction(op, right, left, 2), instruction('addi.w', 4, 4, 1)])
    words.extend([jump('bl', 2), 0, OPS['pcaddu12i'] | 31, instruction('jirl', 5, 31, 3),
                  0, jump('b', 2), 0, instruction('addi.w', 5, 0, 8),
                  instruction('addi.w', 5, 5, -1), OPS['bne'] | 5 << 5 | 65535 << 10])
    for _ in range(length):
        op = rng.choice(list(RR | SHIFT | IMM | UPPER | MEM | BR))
        rd = rng.randrange(30)
        a = rng.randrange(30)
        if op in UPPER:
            words.append(OPS[op] | rng.randrange(1 << 20) << 5 | rd)
        elif op in BR:
            words.extend([instruction(op, rd, a, 2), instruction('xor', rd, a, 1)])
        elif op in MEM:
            size = {'w': 4, 'h': 2, 'b': 1}[op[3]]
            words.append(instruction(op, rd, 30, rng.randrange(-16, 16, size)))
        else:
            words.append(instruction(op, rd, a, rng.randrange(4096 if op in IMM else 32)))
    return words + [OPS['idle'] | 32767]


def fixtures():
    add = instruction('addi.w', 4, 0, 1)
    base = OPS['lu12i.w'] | 0x80004 << 5 | 30
    device = OPS['lu12i.w'] | 0xbfd00 << 5 | 30
    load = instruction('ld.w', 2, 30)
    end = OPS['idle']
    # A long head load gives wrong-path memory time to reach the queue.
    return {
        'illegal': ([add, 0xffffffff, add], 0),
        'jirl_align': ([add, instruction('jirl', 1, 4), end], 0),
        'load_align': ([base, instruction('ld.h', 3, 30, 1), end], 0),
        'store_align': ([base, instruction('st.w', 3, 30, 2), end], 0),
        'fetch': ([add, add, add, end], 4),
        'data': ([base, load, add, end], 5),
        'wrong_path': ([base, load, device, jump('bl', 4), load,
                        instruction('st.w', 1, 30), 0, instruction('or', 3, 1, 0), end], 6),
        'collision': ([base, instruction('mul.w', 3, 30, 30), load, end], 0),
        'drain': ([base, instruction('mul.w', 3, 30, 30), jump('bl', 3), load, 0, load, end], 6),
        'posted': ([base, instruction('st.w', 30, 30), jump('b', 2), 0, load, end], 6),
        'full': ([base, load] + [add] * 35 + [end], 6),
        'load_ring': ([base] + [load] * 36 + [end], 6),
        'store_ring': ([base] + [instruction('st.w', 30, 30, i*4) for i in range(36)] + [end], 6),
    }


def simulate(work, name, words, seed, inject=0, goal=-1):
    image = struct.pack(f'<{len(words)}I', *words)
    (work / f'{name}.bin').write_bytes(image)
    (work / 'image.hex').write_text(''.join(f'{w:08x}\n' for w in words))
    run(['vvp', 'sim', *(['+replay'] if name == 'drain' else []), f'+words={len(words)}', f'+goal={goal}', f'+seed={seed}',
         f'+inject={inject}'], work, f'{name}.txt')
    vm = Machine(image)
    commits, observed = [], set()
    writes, stats = [], []
    for line in (work / f'{name}.txt').read_text().splitlines():
        if '$finish called' in line:
            continue
        kind, *row = line.split()
        if kind == 'COMMIT':
            cycle, pc, insn, rd, data, target, fault = row
            step = vm.step()
            if (inject == 4 and step.pc == BASE + 8) or (inject == 5 and step.pc == BASE + 4):
                step = Step(step.pc, step.insn, 0, 0, step.pc, inject)
                vm.halted = True
            got = Step(int(pc, 16), int(insn, 16), int(rd), int(data, 16), int(target, 16), int(fault))
            check(step == got, name, seed, cycle, step, got)
            commits.append((int(cycle), step))
            observed.add(decode(step.insn))
        elif kind == 'STORE':
            _, addr, mask, data = row
            for i in range(4):
                if int(mask, 16) >> i & 1:
                    writes.append((int(addr, 16) + i, (int(data, 16) >> (8*i)) & 255))
        elif kind == 'STATS':
            stats = list(map(int, row))
        else:
            check(kind in ('FLUSH', 'BUS'), line)
    check(stats and (vm.halted if goal < 0 else len(commits) == goal), name, stats)
    expected = [(a+i, (v >> (8*i)) & 255) for a, size, v in vm.stores for i in range(size)]
    check(expected == writes, name, 'store bytes', expected[:20], writes[:20])
    return commits, observed, stats


def build(work, depths):
    work.mkdir(parents=True)
    rtl = work / 'dut.sv'
    sources = ['cores/parallax', 'cores/lsu/lsu.syl', 'cores/lsu/queue.syl',
               'packages/mul/killable_mul_lo.syl']
    subprocess.run(['sylc', *sources, '--top', 'Parallax', '--param', f'LQ={depths[0]}',
                    '--param', f'SQ={depths[1]}', '--out', rtl], cwd=LAB, check=True)
    run(['iverilog', '-g2012', '-s', 'core_test', '-o', 'sim', rtl,
         HERE / 'core_test.sv'], work, 'build.log')


def reference(root, limi, scala):
    # Include initialized data in the image. The final B 0 provides a common
    # architectural boundary without assuming either implementation halts.
    words = program(8, 64)
    words[-1] = jump('b', 0)
    image = struct.pack(f'<{len(words)}I', *words).ljust(0x4100, b'\0')
    path = root / 'comparison.bin'
    path.write_bytes(image)
    vm = Machine(image)
    goal = 0
    while goal < 1000:
        goal += 1
        if vm.step().pc == BASE + 4 * (len(words) - 1):
            break
    check(goal < 1000, 'reference program did not finish')
    profiles = list(PROFILES) if scala else ['rtl']
    cmd = [sys.executable, '-IB', HERE.parent / 'reference_p' / 'run_test.py',
           '--limi', limi.resolve(), '--work', root / 'upstream', '--image', path,
           '--cycles', '3000', '--profiles', *profiles]
    if scala:
        cmd.extend(['--scala', scala.resolve()])
    run(cmd, root, 'reference.log')
    for profile in profiles:
        work = root / profile
        values = [v for v, in struct.iter_unpack('<I', image)]
        commits, _, _ = simulate(work, 'comparison', values, 8, goal=goal)
        trace = root / 'upstream' / profile / 'trace.txt'
        upstream = [line.split() for line in trace.read_text().splitlines()
                    if line.startswith('COMMIT ')]
        check(len(upstream) >= goal, profile, len(upstream), goal)
        known = []
        with (work / 'cycles.csv').open('w') as report:
            print('ordinal,pc,instruction,reference_cycle,syl_cycle,delta,match', file=report)
            for n, (t, s) in enumerate(commits):
                _, cycle, pc, rd, value, _, _, fault = upstream[n]
                ref = (int(pc, 16), int(rd), int(value, 16), int(fault))
                local = (s.pc, s.rd, s.data, s.fault)
                op = decode(s.insn)
                if ref != local:
                    # limi omits register SLL.W from shiftCtrl.valid. Retain
                    # both observed values and fail on any other divergence.
                    check(op == 'sll.w' and ref == (s.pc, s.rd, 0, 1),
                          profile, n, op, ref, local)
                    known.append(dict(ordinal=n, op=op, reference=ref, syl=local))
                print(n, hex(s.pc), op, cycle, t, t-int(cycle), int(ref == local),
                      sep=',', file=report)
        check(len(known) == 1, profile, known)
        soc = limi.resolve() / 'soc' if profile == 'rtl' else scala.resolve()
        rerun(profile, root, soc, commits)
        report = dict(profile=profile, compared=goal, reference_cycles=int(upstream[goal-1][1]),
                      syl_cycles=commits[-1][0], differences=known)
        print(report)
        (work / 'comparison.json').write_text(json.dumps(report, indent=2) + '\n')


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--work', required=True, type=Path)
    p.add_argument('--limi', type=Path)
    p.add_argument('--scala', type=Path)
    p.add_argument('--seeds', type=int, default=4)
    p.add_argument('--length', type=int, default=400)
    args = p.parse_args()
    root = args.work.resolve()
    for profile, depths in PROFILES.items():
        work = root / profile
        build(work, depths)
        run(['iverilog', '-g2012', '-s', 'fetch_test', '-o', 'fetch', 'dut.sv',
             HERE / 'fetch_test.sv'], work, 'fetch_build.log')
        run(['vvp', 'fetch'], work, 'fetch_unit.log')
        run(['iverilog', '-g2012', '-s', 'device_test', '-o', 'device', 'dut.sv',
             HERE / 'device_test.sv'], work, 'device_build.log')
        run(['vvp', 'device'], work, 'device_load.log')
        run(['vvp', 'device', '+store'], work, 'device_store.log')
        if args.limi and (profile == 'rtl' or args.scala):
            soc = args.limi.resolve() / 'soc' if profile == 'rtl' else args.scala.resolve()
            run(['iverilog', '-g2012', '-s', 'decoder_test', '-o', 'decoder', 'dut.sv',
                 HERE / 'decoder_test.sv', soc / 'CoreNSCSCC.v'], work, 'decode_build.log')
            run(['vvp', 'decoder'], work, 'decode.log')
        results = {}
        covered = set()
        for name, (words, inject) in fixtures().items():
            commits, seen, stats = simulate(work, name, words, 9 if name == 'collision' else 37, inject)
            if name == 'collision':
                check(stats[4] > 0, stats)
            if name == 'load_ring':
                check(stats[7] == min(16, depths[0]), stats)
            if name == 'store_ring':
                check(stats[8] == depths[1], stats)
            if name == 'drain':
                check(stats[9] == 1, stats)
                replay(LAB, work, depths, name)
            if name == 'posted':
                check(stats[10] == 1, stats)
            if name == 'full':
                check(stats[2] == 16 and stats[5] > 0, stats)
            results[name] = [len(commits), *stats]
        for seed in range(1, args.seeds+1):
            name = f'random{seed}'
            commits, seen, stats = simulate(work, name, program(seed, args.length), seed)
            covered.update(seen)
            check(stats[0] and stats[3] and stats[5] and stats[6], name, stats)
            results[name] = [len(commits), *stats]
        check(covered == set(OPS), set(OPS)-covered, covered-set(OPS))
        print(profile, results, flush=True)
        (work / 'summary.json').write_text(json.dumps(results, indent=2) + '\n')
    if args.limi:
        reference(root, args.limi, args.scala)


if __name__ == '__main__':
    main()
