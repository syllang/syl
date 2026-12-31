#!/usr/bin/env python3
"""Check SystemCore input bytes against committed manifests, independent of supplied checksums."""
import argparse
import hashlib
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
RTL_LOCKS = {'w4': 'rtl.sha256', 'v2': 'rtl-v2.sha256'}


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as src:
        for chunk in iter(lambda: src.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def check(root, filename):
    hashes = {}
    for line in (HERE / filename).read_text().splitlines():
        expected, name = line.split()
        if name in hashes:
            raise ValueError(f'duplicate manifest entry: {name}')
        actual = digest(root / name)
        if expected != actual:
            raise ValueError(f'{root / name}: expected {expected}, got {actual}')
        hashes[name] = actual
    return hashes


def check_rtl(cpu_lab, profile='w4'):
    """Check the frozen V2 package or the exact W4 SystemCore import closure."""
    hashes = check(cpu_lab, RTL_LOCKS[profile])
    if profile == 'v2':
        # The historical archive pins six extra files outside the import graph.
        return hashes
    pending = ['cores/privileged/system.syl']
    seen = set()
    while pending:
        name = pending.pop()
        if name in seen:
            continue
        if name not in hashes:
            raise ValueError(f'{profile}: unlisted RTL source {name}')
        seen.add(name)
        for line in (cpu_lab / name).read_text().splitlines():
            if not re.match(r'^\s*use\b', line):
                continue
            # Both frozen graphs use simple module.symbol imports exclusively.
            match = re.fullmatch(r'\s*use\s+(\w+(?:\.\w+)*)\.\w+\s*', line)
            if not match:
                raise ValueError(f'{name}: unsupported import {line!r}')
            pending.append(match[1].replace('.', '/') + '.syl')
    if seen != hashes.keys():
        raise ValueError(f'{profile}: unreachable RTL sources {sorted(hashes.keys() - seen)}')
    return hashes


def verify(cpu_lab, images, profile='w4'):
    return {'rtl': check_rtl(cpu_lab, profile), 'images': check(images, 'images.sha256')}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cpu_lab', type=Path)
    parser.add_argument('images', type=Path)
    parser.add_argument('--rtl-profile', choices=RTL_LOCKS, default='w4')
    args = parser.parse_args()
    print(json.dumps(verify(args.cpu_lab, args.images, args.rtl_profile), indent=2))
