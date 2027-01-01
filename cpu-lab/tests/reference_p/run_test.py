"""Exercise the two upstream cores, keeping their measured cycles separate."""

import argparse
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
REF = HERE.parents[1] / 'reference' / 'limi'
sys.path.insert(0, str(REF))
import regenerate as gen


def require(condition, context):
    if not condition:
        raise ValueError(context)


def directed():
    # 40 trips through both rings. Taken back edges train the BPU. A final
    # forward branch skips a younger store. B 0 keeps execution inside SRAM.
    words = [
        0x02801c01,  # addi.w r1,r0,7
        0x02bff402,  # addi.w r2,r0,-3
        0x001c0823,  # mul.w r3,r1,r2
        0x15008004,  # lu12i.w r4,0x80400
        0x0280a006,  # addi.w r6,r0,40
        0x29800083,  # st.w r3,r4,0
        0x28800085,  # ld.w r5,r4,0
        0x02801084,  # addi.w r4,r4,4
        0x028004a3,  # addi.w r3,r5,1
        0x02bffcc6,  # addi.w r6,r6,-1
        0x5fffecc0,  # bne r6,r0,-20
        0x58000800,  # beq r0,r0,+8
        0x29800081,  # wrong-path st.w r1,r4,0
        0x50000000,  # b 0
    ]
    return struct.pack(f'<{len(words)}I', *words)


def compile_core(profile, soc, work):
    work.mkdir(parents=True)
    core = soc / 'CoreNSCSCC.v'
    source = core.read_text()
    files = [core, soc / 'UartAxiController.v']
    for name in re.findall(r'\$readmemb\("([^"]+)"', source):
        require(re.fullmatch(r'CoreNSCSCC\.v_\w+\.bin', name), name)
        shutil.copyfile(soc / name, work / name)
        files.append(soc / name)
    depths = []
    for queue in ('Load', 'Store'):
        ids = re.findall(rf'\breg\s+{queue}RingBufferPlugin_logic_storage_slotsReg_(\d+)_valid;', source)
        require(sorted(map(int, ids)) == list(range(len(ids))), ids)
        depths.append(len(ids))
    require(depths == {'rtl': [8, 8], 'scala': [32, 16]}[profile], (profile, depths))
    suffix = 'Firing' if profile == 'rtl' else 'Fireing'
    with (work / 'prf.svh').open('w') as sv:
        for i in range(64):
            print(f'assign prf[{i}] = dut.PhysicalRegFilePlugin_logic_regFile_{i};', file=sv)
        print(f'`define MUL_READ dut.mul_s1_ReadRegs_is{suffix}', file=sv)
        print(f'`define MUL_WRITE dut.mul_s7_Writeback_is{suffix}', file=sv)
    bench, ip = HERE / 'core_test.sv', REF / 'mult_gen_0.sv'
    subprocess.run(['iverilog', '-g2012', '-DSYNTHESIS', '-s', 'core_test',
                    '-o', 'sim', bench, ip, core], check=True, cwd=work)
    return {'depths': depths, 'sha256': {p.name: gen.digest(p) for p in files + [bench, ip]}}


def simulate(work, cycles, words, name, cold_x=False, queues=True):
    trace = work / name
    cmd = ['vvp', 'sim', f'+cycles={cycles}', f'+words={words}']
    if queues:
        cmd.append('+queues')
    with trace.open('w') as log:
        subprocess.run(cmd + (['+cold_x'] if cold_x else []), cwd=work,
                       stdout=log, check=True, timeout=300)
    events = []
    for line in trace.read_text().splitlines():
        if '$finish called' in line:
            continue
        row = line.split()
        require(row and row[0] in ('COMMIT', 'FLUSH', 'MUL', 'PRODUCT', 'STORE', 'QUEUE'), line)
        events.append(row)
    trace.write_text(''.join(' '.join(row) + '\n' for row in events))
    return events


def check(events, vm, image, depths):
    # Import the separate P1 architectural interpreter only for the built-in test.
    sys.path.insert(0, str(vm.parent))
    import vm_test
    require(Path(vm_test.__file__).resolve() == vm.resolve(), vm)
    machine = vm_test.Machine(image)
    queues = [{0}, {0}]
    commits = []
    stores = []
    flushes = {}
    multipliers = {}
    last_store = -2
    for kind, cycle, *data in events:
        t = int(cycle)
        if kind == 'QUEUE':
            for q, ptr in zip(queues, data):
                q.add(int(ptr))
        elif kind == 'COMMIT':
            pc, rd, value, rob, miss, fault = data
            require(t not in flushes and (not commits or t > commits[-1]), (kind, cycle))
            step = machine.step()
            actual = (int(pc, 16), int(rd), int(value, 16), int(fault))
            expected = (step.pc, step.rd, step.data, step.fault)
            require(actual == expected, (kind, t, actual, expected))
            require(0 <= int(rob) < 32, rob)
            if int(miss):
                flushes[t + 1] = step.target
            commits.append(t)
        elif kind == 'STORE':
            addr, be, value = [int(s, 16) for s in data]
            require(be == 15, data)
            # SRAM holds WE across several edges. Collapse only contiguous
            # identical samples and preserve every sampled edge in the trace.
            txn = (addr, 4, value)
            if last_store != t - 1 or stores[-1] != txn:
                require(len(stores) < len(machine.stores), ('uncommitted store', t, data))
                stores.append(txn)
            last_store = t
        elif kind == 'FLUSH':
            require(t in flushes and flushes.pop(t) == int(data[0], 16), (kind, t, data))
        elif kind == 'MUL':
            a, b = (vm_test.signed(int(s, 16)) for s in data)
            multipliers[t + 6] = (a * b) & ((1 << 64) - 1)
        elif kind == 'PRODUCT':
            require(multipliers.pop(t, None) == int(data[0], 16), (kind, t, data))
    require(queues == [set(range(n)) for n in depths], queues)
    require(not flushes and not multipliers, (flushes, multipliers))
    require(len(stores) == 40 and machine.stores == stores, (machine.stores, stores))
    require(machine.pc == vm_test.BASE + len(image) - 4 and len(commits) > 246, len(commits))
    require(any(e[0] == 'MUL' for e in events) and any(e[0] == 'FLUSH' for e in events), 'coverage')
    return {'commits': len(commits), 'first': commits[0], 'last': commits[-1],
            'stores': len(stores), 'vm_sha256': gen.digest(vm),
            'events': [row for row in events if row[0] in ('MUL', 'PRODUCT', 'FLUSH')]}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--limi', type=Path, required=True)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--cache', type=Path)
    parser.add_argument('--scala', type=Path, help='Reuse an already regenerated soc directory')
    parser.add_argument('--profiles', nargs='+', choices=['rtl', 'scala'], default=['rtl', 'scala'])
    parser.add_argument('--vm', type=Path, default=HERE.parent / 'parallax' / 'vm_test.py')
    parser.add_argument('--image', type=Path)
    parser.add_argument('--cycles', type=int, default=3500)
    args = parser.parse_args()
    source = args.limi.resolve()
    gen.verify(source)
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    image = args.image.read_bytes() if args.image else directed()
    require(0 < len(image) <= 4 << 20 and len(image) % 4 == 0 and args.cycles > 0, 'image/cycles')
    with (work / 'program.bin').open('xb') as binary:
        binary.write(image)
    for profile in args.profiles:
        out = work / profile
        if profile == 'rtl':
            soc = source / 'soc'
        elif args.scala:
            soc = args.scala.resolve()
        else:
            soc = gen.regenerate(source, work / 'rebuild', args.cache or work / 'jars')
        metadata = compile_core(profile, soc, out)
        padded = image + struct.pack('<I', 0x50000000) * min(64, ((4 << 20) - len(image)) // 4)
        (out / 'image.hex').write_text(''.join(f'{w:08x}\n' for w, in struct.iter_unpack('<I', padded)))
        words = len(padded) // 4
        events = simulate(out, args.cycles, words, 'trace.txt', queues=not args.image)
        require(any(e[0] == 'COMMIT' for e in events), f'{profile} no commits')
        metadata.update(profile=profile, revision=gen.REVISION, cycles=args.cycles,
                        image=gen.digest(work / 'program.bin'), trace=gen.digest(out / 'trace.txt'))
        if not args.image:
            metadata.update(check(events, args.vm, image, metadata['depths']))
            # A one-cycle latency slip must be observable even with the same product.
            mutant = [e.copy() for e in events]
            product = next(e for e in mutant if e[0] == 'PRODUCT')
            product[1] = str(int(product[1]) + 1)
            try:
                check(mutant, args.vm, image, metadata['depths'])
            except ValueError as error:
                require('PRODUCT' in str(error), error)
                metadata['late_product_rejected'] = str(error)
            else:
                raise ValueError('delayed multiplier escaped comparison')
            replay = simulate(out, args.cycles, words, 'replay.txt')
            require(events == replay, 'same-profile replay diverged')
            cold = simulate(out, 200, words, 'uninitialized.txt', True)
            metadata['uninitialized_commits_200'] = sum(e[0] == 'COMMIT' for e in cold)
        summary = json.dumps(metadata, indent=2)
        (out / 'summary.json').write_text(summary + '\n')
        print(summary, flush=True)


if __name__ == '__main__':
    main()
