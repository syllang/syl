#!/usr/bin/env python3
"""Compile an ordinary Syl policy against a read-only CPU lab package."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess


def build(lab, out, cache=False, fp=False, disabled=False):
    lab, out = lab.resolve(), out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    package = lab/'cores/privileged'
    if disabled:
        source, top = package/'system.syl', 'SystemCore'
    else:
        source, top = out/'installed.syl', 'InstalledCore'
        shutil.copyfile(package/'installed.syl.in', source)
        if not (lab/'extensions/policy.syl').is_file():
            raise ValueError('expected extensions/policy.syl defining cell Policy')
    options = ['--param', f'CACHE={str(cache).lower()}', '--param', f'F={str(fp).lower()}',
               '--param', f'D={str(fp).lower()}']
    if disabled:
        options += ['--param', 'EXT=false']
    compiler = os.getenv('SYLC', 'sylc')
    command = [compiler, '--package-root', lab, '--top', top, *options, source,
               '--out', out/'core.sv', '--source-map', out/'sources.json']
    subprocess.run(command, check=True, cwd=out)
    inputs = [source, out/'core.sv', out/'sources.json']
    if not disabled:
        inputs.append(lab/'extensions/policy.syl')
    manifest = dict(top=top, options=options,
                    sha256={p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in inputs})
    (out/'install.json').write_text(json.dumps(manifest, indent=2) + '\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--lab', type=Path, default=Path(os.getenv('CPU_LAB', '.')))
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--cache', action='store_true')
    parser.add_argument('--fp', action='store_true')
    parser.add_argument('--disabled', action='store_true')
    args = parser.parse_args()
    build(args.lab, args.out, args.cache, args.fp, args.disabled)
