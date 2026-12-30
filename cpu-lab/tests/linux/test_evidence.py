#!/usr/bin/env python3
"""Compare actual QEMU and RTL captures and exercise rejection paths."""
import argparse
import json
from pathlib import Path

from test_boot import SOC, verify


def read(path, target):
    status = json.loads((path / 'status.json').read_text())
    if (status.get('target') != target or not status.get('passed') or status.get('returncode') != 0
            or status.get('images') != (SOC / 'SHA256SUMS').read_text().splitlines()):
        raise ValueError(f'wrong target, payload or failed run in {path}')
    serial = (path / 'serial.log').read_bytes()
    events = (path / 'events.log').read_text()
    result = verify(serial.decode().replace('\r\n', '\n'), events, target)
    for key in ('traps', 'user_ecalls'):
        if result[key] != status[key]:
            raise ValueError(f'{key} differs in {path}')
    return serial, events, result


def compare(reference, target):
    uart, _, baseline = read(reference, 'qemu')
    actual, events, result = read(target, 'syl')
    if actual != uart or baseline['user_ecalls'] != result['user_ecalls']:
        raise ValueError('serial or user syscall PCs differ from reference')
    print(target, result)
    text = actual.decode().replace('\r\n', '\n')
    for broken, trace in [
        (text.replace('round 4', 'round 3'), events),
        (text, events.replace('retire mode=0 ', 'retire mode=1 ')),
        (text, events.replace('cause=8 ', 'cause=9 ', 1)),
        (text, events.replace('async=1 cause=5 ', 'async=1 cause=7 ')),
        (text, events.replace('shutdown=5555', 'shutdown=13333')),
    ]:
        try:
            verify(broken, trace, 'syl')
        except ValueError:
            continue
        raise ValueError('checker accepted a damaged capture')
    print('UART, user syscall PCs and five negative controls passed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('qemu', type=Path)
    parser.add_argument('syl', type=Path, nargs='+')
    args = parser.parse_args()
    for path in args.syl:
        compare(args.qemu, path)
