#!/usr/bin/env python3
"""Compare two SystemCore runs, including prefixes. Use test_accept.py for full boots."""
import argparse
import json
import re
import struct
from itertools import zip_longest
from pathlib import Path

BLOCK = 65536
FIELDS = {
    1: 'addr bytes store wdata rdata mem_error'.split(),
    2: 'pc mode insn rd data'.split(),
    3: 'pc mode reason target badaddr satp status'.split(),
    4: 'ticks irq'.split(),
}
COMMON = ('cache mode threads assertions init cycles retired traps bus writes pc shutdown '
          'finished compare checksum raw_start raw_end').split()


def chunks(path, cycles):
    lines = (path / 'chunks.txt').read_text().splitlines()
    if len(lines) != (cycles + BLOCK - 1) // BLOCK:
        raise ValueError(f'{path}: wrong number of chunks')
    for i, line in enumerate(lines):
        start, end = i * BLOCK, min(cycles, (i + 1) * BLOCK)
        if not re.fullmatch(f'{start} {end} [0-9a-f]{{64}}', line):
            raise ValueError(f'{path}: malformed chunk starting at {start}')
        yield line


def records(path):
    with path.open('rb') as data:
        while header := data.read(16):
            cycle, tag = struct.unpack('<QQ', header)
            fields = FIELDS[tag]
            values = struct.unpack('<' + 'Q' * len(fields), data.read(8 * len(fields)))
            yield {'cycle': cycle, 'tag': tag, **dict(zip(fields, values))}


def first_difference(left, right):
    for a, b in zip_longest(records(left), records(right)):
        if a != b:
            cycle = min(row['cycle'] for row in (a, b) if row is not None)
            field = next((k for k in a if a[k] != b.get(k)), None) if a and b else 'missing'
            return {'cycle': cycle, 'field': field, 'left': a, 'right': b}
    return None


def compare(left, right):
    a, b = (json.loads((p / 'summary.json').read_text()) for p in (left, right))
    if (a['mode'] not in ('detail', 'hot') or
            any(a[k] != b[k] for k in ['cache', 'mode', 'raw_start', 'raw_end'])):
        raise ValueError('cache, mode and requested raw ranges must match')
    differences = {key: [a[key], b[key]] for key in COMMON if a[key] != b[key]}
    if (left / 'uart.bin').read_bytes() != (right / 'uart.bin').read_bytes():
        differences['uart'] = True
    if a['mode'] == 'detail':
        for i, (x, y) in enumerate(zip_longest(chunks(left, a['cycles']),
                                               chunks(right, b['cycles']))):
            if x != y:
                end = min((i + 1) * BLOCK, max(a['cycles'], b['cycles']))
                differences['replay'] = [i * BLOCK, end]
                break
        for name in ('raw.bin', 'events.bin', 'traps.bin'):
            mismatch = first_difference(left / name, right / name)
            if mismatch:
                differences[name] = mismatch
    return differences


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('left', type=Path)
    parser.add_argument('right', type=Path)
    args = parser.parse_args()
    try:
        diff = compare(args.left, args.right)
    except (OSError, ValueError, KeyError, TypeError, struct.error) as error:
        parser.error(str(error))
    print(json.dumps({'equal': not diff, 'differences': diff}, indent=2))
    raise SystemExit(int(bool(diff)))
