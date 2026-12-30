#!/usr/bin/env python3
"""Check V2 input bytes against committed manifests, independent of supplied checksums."""
import argparse
import hashlib
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent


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
        actual = digest(root / name)
        if expected != actual:
            raise ValueError(f'{root / name}: expected {expected}, got {actual}')
        hashes[name] = actual
    return hashes


def verify(cpu_lab, images):
    return {'rtl': check(cpu_lab, 'rtl.sha256'), 'images': check(images, 'images.sha256')}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cpu_lab', type=Path)
    parser.add_argument('images', type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.cpu_lab, args.images), indent=2))
