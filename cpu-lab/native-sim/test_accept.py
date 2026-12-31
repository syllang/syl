#!/usr/bin/env python3
"""Independent acceptance of both Linux runners against explicit W4 or legacy V2 evidence."""
import argparse
import hashlib
import json
import re
import struct
from pathlib import Path

IMAGES = {
    'firmware.bin': '7adc90da932c69fb6c0af401feed6662e4372ebe42739e00b833ca6ad129b6dc',
    'board.dtb': '159c2dcdc4434d2edfab2299318aa414492ed4e68be83a299ce951a4afb6bd1c',
    'Image': 'd98009646480380f1482586a46eab304e4300b28deee4a10c97992e18d1bdc61',
    'kernel.config': 'd5cd961022d36c39375cce0bf9728c1d2e728a898d6bf3d59032f51c3a6b0afb',
    'rootfs.cpio': 'ab64e15481cedecb8ed6a06967d117deb9eaf4909d15139d896756f53fd4868d',
    'init': '91a55470d216705a90fba2427835fcc20a91d85bf02203c67dee1d3ff8f3b528',
}
UART = 'ce7f7e98ed6bf7a960cd3811308e384da3bda3809695690209c04a88e33bf9c2'
# Hash of V2/work/run-{true,false}/events.log, including its final newline.
V2 = {
    True: (104366159, 18658585, 5412, 'be9dbd1a331e6dff7671e26c5f784963e2fa7ee08bd9ebaaf018d3e2ddc5655d'),
    False: (85931043, 19152409, 5283, '318aba7ad98ee4a7d37759c2f2a9871125077129c62bb167f0e4e76b141cf5a1'),
}
# Frozen W4 reference. Digest the complete ordered chunk list and sparse
# binary events independently of the historical V2 text representation.
W4 = {
    True: dict(cycles=104366159, retired=18658585, traps=5412, bus=15747769,
               writes=1931214, compare=10470598, checksum=17591242805629453572),
    False: dict(cycles=85931043, retired=19152409, traps=5283, bus=28432430,
                writes=2692456, compare=8599196, checksum=15696954772455535471),
}
W4_CHUNKS = {
    True: 'e033ef4f622ef9d31f48cef909c7d14c4df607f56cd7bbc13b30a004de1fa96a',
    False: '6304e1ce5319537cbf1572bbe28909e491cb69b94bf4d60b2124c20628a46724',
}
W4_EVENTS = {
    True: '0009ab44b7040f0f8e5fa78659d2f6ae7905f7c4af680863b69f5cf54c4e77b5',
    False: 'c16866d53153ed9b81416ea8c8703130b4a74ddf9176f6a607b39e052ff61472',
}
CALLS = [0x1121c] + [0x112c8, 0x11320] * 8 + [0x113f0, 0x113c0]
CHUNK = 65536
FIELDS = {
    4: 'cycle tag ticks irq',
    1: 'cycle tag addr bytes store wdata rdata error',
    2: 'cycle tag pc mode insn rd data',
    3: 'cycle tag pc mode reason target badaddr satp status',
}
COMMON = 'cycles retired traps bus writes pc shutdown compare checksum threads init assertions cache finished'.split()


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check_images(images):
    for name, digest in IMAGES.items():
        require(sha((images / name).read_bytes()) == digest, f'wrong boot input {name}')


def records(data):
    offset = 0
    while offset < len(data):
        cycle, tag = struct.unpack_from('<QQ', data, offset)
        require(tag in FIELDS, f'unknown event at {cycle}')
        width = len(FIELDS[tag].split())
        yield struct.unpack_from(f'<{width}Q', data, offset)
        offset += width * 8


def chunks(path, cycles):
    rows = (path / 'chunks.txt').read_bytes().splitlines(keepends=True)
    require(len(rows) == (cycles + CHUNK - 1) // CHUNK, f'{path} chunk count')
    result = []
    for start, row in zip(range(0, cycles, CHUNK), rows):
        end = min(start + CHUNK, cycles)
        require(re.fullmatch(rb'%d %d [a-f0-9]{64}\n' % (start, end), row),
                f'{path} malformed chunk at {start}')
        result.append((start, end, row.split()[2].decode()))
    return result


def v2_events(path, summary, uart, rtl_profile='v2'):
    """Reconstruct exactly what the independent legacy C++ bench logged."""
    out = hashlib.sha256()
    tx, traps, calls, shutdown = bytearray(), bytearray(), [], []
    first = [None] * 4
    previous = (-1, 0)
    compare = 2**64 - 1
    for row in records((path / 'events.bin').read_bytes()):
        c, tag, *args = row
        require(4 <= c < summary['cycles'] and previous < (c, tag), f'event order {row}')
        previous = c, tag
        if tag == 1:
            addr, size, store, write, read, error = args
            require(store in (0, 1) and not error and (store or not write), f'bad bus {row}')
            data = write if store else read
            if addr == 0x2004000:
                require(read == compare, f'not old compare at {c}')
                if store:
                    compare = write
            if store and addr == 0x10000000:
                tx.append(write & 255)
            if store and addr == 0x100000:
                shutdown.append((c, size, write))
            text = f'bus store={store} addr={addr:x} bytes={size:x} data={data:x} err={error}'
        elif tag == 2:
            pc, mode, insn, rd, data = args
            if first[mode] is None:
                first[mode] = dict(cycle=c, pc=pc, insn=insn)
            text = f'retire mode={mode} pc={pc:x} insn={insn:x} rd={rd:x} data={data:x}'
        else:
            pc, mode, reason, target, badaddr, satp, status = args
            traps.extend(struct.pack('<9Q', *row))
            if reason == 8:
                require(mode == 0 and satp >> 60 == 8, f'non Sv39 user ecall at {c}')
                calls.append(pc)
            text = (f'trap async={reason >> 63} cause={reason & 63:x} pc={pc:x} mode={mode:x} '
                    f'target={target:x} badaddr={badaddr:x} satp={satp:x} status={status:x}')
        out.update(f'{c} {text}\n'.encode())
    if summary['engine'] == 'cpu-jit':
        require(first == summary['first_retire'], f'{path} first retire mismatch')
    require(tx == uart, f'{path} UART side effects')
    require(shutdown == [(summary['cycles'] - 1, 4, 0x5555)], f'{path} shutdown')
    require(calls == CALLS, f'{path} user ecall PCs')
    require(compare == summary['compare'], f'{path} timer compare')
    require(traps == (path / 'traps.bin').read_bytes() and len(traps) == summary['traps'] * 72,
            f'{path} traps')
    out.update(('{cycles} cycles retired={retired} traps={traps} pc={pc:x} '
                'shutdown={shutdown:x}\n').format(**summary).encode())
    if rtl_profile == 'w4':
        check_w4_trace(path, summary['cache'])
    else:
        require(out.hexdigest() == V2[summary['cache']][3], f'{path} V2 event mismatch {out.hexdigest()}')


def check_w4_trace(path, cache):
    for name, expected in [('chunks.txt', W4_CHUNKS), ('events.bin', W4_EVENTS)]:
        require(sha((path / name).read_bytes()) == expected[cache], f'{path} W4 {name} mismatch')


def check_pair(cache, paths, mode='detail', rtl_profile='v2'):
    require(rtl_profile in ('w4', 'v2'), 'unknown RTL profile')
    expected = dict(cache=cache, pc=0x80000144, shutdown=0x5555, finished=True,
                    mode=mode, threads=1, init='zero', assertions=True, raw_start=0, raw_end=0)
    if rtl_profile == 'w4':
        expected.update(W4[cache])
    else:
        cycles, retired, traps, _ = V2[cache]
        expected.update(cycles=cycles, retired=retired, traps=traps)
    cycles = expected['cycles']
    comparable = []
    for path, engine in zip(paths, ['verilator', 'cpu-jit'], strict=True):
        s = json.loads((path / 'summary.json').read_text())
        for k, v in dict(expected, engine=engine).items():
            require(type(s[k]) is type(v) and s[k] == v, f'{path} {k} expected {v}, got {s[k]}')
        for key in ['bus', 'writes', 'compare', 'checksum', 'first_ns', 'hot_ns']:
            require(type(s[key]) is int and 0 <= s[key] < 2**64, f'{path} {key}')
        require(0 < s['writes'] < s['bus'] <= cycles and 0 < s['first_ns'] <= s['hot_ns'],
                f'{path} counts')
        if engine == 'cpu-jit':
            require(s['fallback'] is None and s['code_bytes'] > 0 and s['jit_edges'] == cycles
                    and s['jit_ns'] > 0 and s['frontend_ns'] > 0 and s['phase'] in ('full', 'requests'),
                    f'{path} missing native execution evidence')
        uart = (path / 'uart.bin').read_bytes()
        require(len(uart) == 620 and sha(uart) == UART, f'{path} UART')
        if mode == 'detail':
            require((path / 'raw.bin').stat().st_size == 0, f'{path} unexpected raw records')
            v2_events(path, s, uart, rtl_profile)
            if comparable:
                for name in ('chunks.txt', 'events.bin', 'raw.bin', 'traps.bin'):
                    require((paths[0] / name).read_bytes() == (path / name).read_bytes(),
                            f'{name} differs')
            chunks(path, cycles)
        comparable.append({k: s[k] for k in COMMON})
    require(comparable[0] == comparable[1], f'final states differ {comparable}')
    return comparable[0]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('command', choices=['check'])
    p.add_argument('images', type=Path)
    p.add_argument('cache', choices=['true', 'false'])
    p.add_argument('verilator', type=Path)
    p.add_argument('native', type=Path)
    p.add_argument('--hot', action='store_true')
    p.add_argument('--detail', nargs=2, type=Path)
    p.add_argument('--rtl-profile', choices=('w4', 'v2'), default='v2')
    a = p.parse_args()
    check_images(a.images)
    mode = 'hot' if a.hot else 'detail'
    state = check_pair(a.cache == 'true', [a.verilator, a.native], mode, a.rtl_profile)
    if a.hot:
        require(a.detail and state == check_pair(a.cache == 'true', a.detail, rtl_profile=a.rtl_profile),
                'hot vs detail mismatch')
    print(json.dumps(dict(state, passed=True, mode=mode, rtl_profile=a.rtl_profile)))


if __name__ == '__main__':
    main()
