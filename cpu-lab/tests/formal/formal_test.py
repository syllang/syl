"""Prove properties of actual Syl instances; keep SAT witnesses for replay."""
import argparse
import hashlib
import json
import shutil
import subprocess
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from replay_test import replay, unit_replay

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]
PAIR = 'formal/pair.syl'
PORT = 'packages/protocol/ports.syl'
MUL = 'packages/mul/killable_mul_lo.syl'
FX = 'extensions/fx.syl'
MUTATIONS = {
    'reuse': (PAIR, 'free_id and not flush', 'not flush'),
    'collision': (PAIR, 'grant and not locked', 'grant'),
    'resurrection': (PAIR, 'D, true>', 'D, false>'),
    'lost_store': (PAIR, 'D, false>', 'D, true>'),
    'duplicate': (PORT, 'send => 3,', 'send => 2,'),
}


def execute(work, cmd, log, expected=0):
    with (work / log).open('w') as output:
        proc = subprocess.run(cmd, cwd=work, stdout=output, stderr=subprocess.STDOUT,
                              timeout=180)
    if proc.returncode != expected:
        raise RuntimeError(f'{cmd} returned {proc.returncode}, see {work / log}')


def prepare(work, src, name, sylc):
    work.mkdir()
    latency = int(name[-1]) if name.startswith('mul') else None
    if latency:
        top, source, harness = 'KillableMulLo', MUL, 'mul_test.sv'
        params = ['--param', 'WIDTH=32', '--param', f'LATENCY={latency}']
    elif name == 'cfu':
        top, source, harness = 'CountCfu', FX, 'cfu_test.sv'
        params = ['--param', 'T=2']
    else:
        top, source, harness, params = 'EffectPair', PAIR, 'pair_test.sv', []
    for path in ([PAIR, PORT] if source == PAIR else [source]):
        dest = work / path
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(src / path, dest)
    if name in MUTATIONS:
        path, match, replacement = MUTATIONS[name]
        file = work / path
        text = file.read_text()
        if text.count(match) != 1:
            raise ValueError(f'mutant {name} did not match exactly once')
        file.write_text(text.replace(match, replacement))
    shutil.copyfile(HERE / harness, work / harness)
    execute(work, [sylc, '--package-root', '.', '--top', top, *params, source,
                   '--out', 'dut.sv'], 'emit.log')
    return harness, (f'-DLATENCY={latency}' if latency else '')


def check(work, harness, flags, mode, depth=0, fail=False):
    engine = 'abc pdr' if mode == 'prove' else 'smtbmc bitwuzla'
    limit = f'depth {depth}' if depth else ''
    if mode == "cover" and harness in {"mul_test.sv", "pair_test.sv"}:
        flags += " -DLEGAL_HOST"
    (work / f'{mode}.sby').write_text(f"""[options]
mode {mode}
{limit}
[engines]
{engine}
[script]
read -formal -sv {flags} dut.sv {harness}
prep -top Check
[files]
dut.sv
{harness}
""")
    execute(work, ['sby', f'{mode}.sby'], f'{mode}.log', 2 if fail else 0)
    status = 'FAIL' if fail else 'PASS'
    result = (work / mode / status).read_text()
    if fail and ('failed assertion' not in result or
                 not (work / mode / 'engine_0/trace.yw').is_file()):
        raise ValueError(f'no assertion counterexample in {work}')
    return {'engine': engine, 'depth': depth or None, 'status': status,
            'details': [x.strip() for x in result.splitlines()
                        if 'statement' in x or 'assertion' in x]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--sylc', default='sylc')
    parser.add_argument('--src', type=Path, default=LAB)
    parser.add_argument('--seed', type=int, default=296999)
    args = parser.parse_args()
    sys.path.insert(0, str(args.src / "tests"))
    sylc = str(Path(shutil.which(args.sylc)).resolve())
    out = args.out.resolve()
    out.mkdir(parents=True)
    for tool, option in [(sylc, '--version'), ('sby', '--version'), ('yosys', '-V'),
                         ('bitwuzla', '--version'), ('iverilog', '-V')]:
        execute(out, [tool, option], Path(tool).name + '.version')
    summary = {}
    for name in ['pair', *MUTATIONS, 'mul1', 'mul3', 'mul6', 'cfu']:
        work = out / name
        harness, flags = prepare(work, args.src, name, sylc)
        row = summary[name] = {}
        row['sha256'] = {str(p.relative_to(work)): hashlib.sha256(p.read_bytes()).hexdigest()
                         for p in sorted(work.rglob('*')) if p.suffix in {'.syl', '.sv'}}
        fault = name in MUTATIONS
        if fault:
            row['expected_failure'] = check(work, harness, flags, 'bmc', 10, True)
        else:
            row['prove'] = check(work, harness, flags, 'prove')
            row['cover'] = check(work, harness, flags, 'cover', 22)
        if harness == 'pair_test.sv':
            row['simulation'] = replay(work, sylc, fault, args.seed)
        else:
            latency = int(name[-1]) if name.startswith("mul") else None
            row["simulation"] = unit_replay(work, sylc, args.seed, latency)
        (out / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n')
        print(name, row.get('simulation', row.get('cover')), flush=True)


if __name__ == '__main__':
    main()
