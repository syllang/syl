"""Build a Parallax profile in a new standalone directory, without editing the host."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tomllib

HERE = Path(__file__).resolve().parent
LAB = HERE.parents[1]


def binding(cell, opcode, latency, native=False):
    decoder = ''
    if native:
        imports = 'use bindings.extra.PDecode\nuse bindings.extra.p_execute'
        decoder = 'signal operation: UInt<3>\n    place PDecode(w: decode_word, operation: operation)\n    '
        match = 'decode_word[31] and (operation eq 6)'
        compute = 'result := p_execute(issue_word, lhs, rhs)'
    elif cell:
        imports = f'use extension.operation.{cell}'
        match = f'decode_word[31:15] eq {opcode >> 15}'
        compute = f'place {cell}(lhs: lhs, rhs: rhs, value: result)'
    else:
        imports = 'use bindings.extra.p_two_read\nuse bindings.extra.p_execute'
        match = 'p_two_read(decode_word)'
        compute = 'result := p_execute(issue_word, lhs, rhs)'
    return f"""use cores.parallax.multiply.LaMul
use packages.mul.killable_mul_lo.MulLoDelay
{imports}

cell LaProducts(
    clk: in Clock, rst: in Reset<Sync, ActiveHigh>, flush: in Bit,
    decode_word: in UInt<32>, issue_word: in UInt<32>, extra: out Bit, multiply: in Bit,
    req_valid: in Bit, req_ready: out Bit,
    lhs: in UInt<32>, rhs: in UInt<32>, req_token: in UInt<32>,
    rsp_valid: out Bit, rsp_token: out UInt<32>, rsp_value: out UInt<32>,
) {{
    {decoder}extra := {match}
    signal mv: Bit
    signal mr: Bit
    signal mt: UInt<32>
    signal md: UInt<32>
    place LaMul(
        clk: clk, rst: rst, flush: flush, req_valid: req_valid and multiply,
        req_ready: mr, lhs: lhs, rhs: rhs, req_token: req_token,
        rsp_valid: mv, rsp_token: mt, rsp_value: md,
    )
    signal pending: Bit
    signal data: UInt<32>
    signal token: UInt<32>
    signal result: UInt<32>
    {compute}
    signal advance: Bit := not rst and not flush and (not pending or not mv)
    place MulLoDelay<32, {latency}>(
        clk: clk, rst: rst, flush: flush, advance: advance,
        kill_valid: 0, kill_token: 0,
        in_valid: req_valid and not multiply, in_value: result, in_token: req_token,
        out_valid: pending, out_value: data, out_token: token, drain: not mv,
    )
    req_ready := select priority {{ multiply => mr, default => advance, }}
    rsp_valid := mv or (pending and not rst and not flush)
    rsp_token := select priority {{ mv => mt, default => token, }}
    rsp_value := select priority {{ mv => md, default => data, }}
}}
"""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def install(config, work, assembly=None, native=None, dependencies=()):
    spec = tomllib.loads(config.read_text()) if config else {}
    require(not spec.keys() - {'lq', 'sq', 'operation'}, 'unknown profile field')
    lq, sq = spec.get('lq', 8), spec.get('sq', 8)
    require(type(lq) is int and 1 <= lq <= 32, 'lq expects 1..32')
    require(type(sq) is int and 1 <= sq <= 16, 'sq expects 1..16')
    op = spec.get('operation')
    require(not (assembly and native), 'choose just one binding')
    if native:
        require(op is None, 'both operation and native binding request the same execution slot')
    if assembly:
        require(op is None, 'both operation and assembly request the same execution slot')
        plan = json.loads((assembly / 'plan.json').read_text())
        require(plan['host'] == 'P', 'assembly requires host P')
        slot = plan['slots']['alu']
        decode, unit = slot['decode'], slot['unit']
        require(decode['mask'] == 0xffff8000 and decode['value'] >= 0x80000000 and
                decode['operands'] == 2 and decode['effect'] == 'gpr', 'expected custom R type')
        require(unit['protocol'] == 'Map' and unit['latency'] == 0, 'expected combinational map')
        require(slot['read'] == [0, 1] and slot['destination'] == 0, 'expected two reads and one write')
        require(re.fullmatch(r'[a-zA-Z_]\w*(\.[a-zA-Z_]\w*)+', unit['circuit']), 'invalid map name')
        implementation = '/'.join(unit['circuit'].split('.')[:-1]) + '.syl'
    if op is not None:
        require(isinstance(op, dict) and set(op) == {'opcode', 'latency', 'cell', 'source'},
                'one operation requires opcode, latency, cell, source')
        opcode, latency, cell = op['opcode'], op['latency'], op['cell']
        require(type(opcode) is int and 0x80000000 <= opcode < 1 << 32 and opcode & 32767 == 0,
                'opcode conflicts with the reserved LA32R half or has nonzero register bits')
        require(type(latency) is int and 1 <= latency <= 16, 'latency expects 1..16')
        require(isinstance(cell, str) and re.fullmatch(r'[A-Za-z_][A-Za-z_0-9]*', cell),
                'cell expects an identifier')
        require(isinstance(op['source'], str), 'source expects a Syl file')
        source = (config.parent / op['source']).resolve()
        require(source.suffix == '.syl' and source.is_file(), 'source expects a Syl file')
        require(source.is_relative_to(config.parent), 'source must be inside the downstream package')
    work.mkdir(parents=True)
    paths = {}
    inputs = ['cores/parallax/' + p.name for p in HERE.glob('*.syl')
              if (op is None and not assembly and not native) or p.name != 'profile.syl']
    inputs += ['cores/lsu/lsu.syl', 'cores/lsu/queue.syl', 'packages/mul/killable_mul_lo.syl']
    if native:
        inputs += ['extensions/fx.syl', 'cores/ooo/base.syl']
    for name in dependencies:
        require(re.fullmatch(r'([A-Za-z_]\w*/)+[A-Za-z_]\w*\.syl', name),
                'dependency expects package/module.syl relative to cpu-lab')
        require(name not in inputs and not name.startswith(('bindings/', 'extension/', 'cores/parallax/')),
                f'duplicate dependency {name}')
        inputs.append(name)
    for name in sorted(inputs):
        dst = work / name
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(LAB / name, dst)
        paths[name] = str(LAB / name)
    if op is not None:
        (work / 'extension').mkdir()
        shutil.copyfile(source, work / 'extension/operation.syl')
        paths['extension/operation.syl'] = str(source)
        (work / 'cores/parallax/profile.syl').write_text(binding(cell, opcode, latency))
        paths['cores/parallax/profile.syl'] = str(config)
    if assembly:
        for name in ['bindings/extra.syl', implementation]:
            src = assembly / 'src' / name
            target = work / name
            target.parent.mkdir(parents=True, exist_ok=True)
            require(not target.exists(), f'{name} shadows host source')
            shutil.copyfile(src, target)
            paths[name] = str(src)
        (work / 'cores/parallax/profile.syl').write_text(binding(None, None, 1))
        paths['cores/parallax/profile.syl'] = str(assembly / 'plan.json')
    if native:
        (work / 'bindings').mkdir()
        for name, src in [('p0', LAB / 'profiles/c/bindings/p0.syl'), ('extra', native)]:
            dst = f'bindings/{name}.syl'
            shutil.copyfile(src, work / dst)
            paths[dst] = str(src)
        (work / 'cores/parallax/profile.syl').write_text(binding(None, None, 1, native=True))
        paths['cores/parallax/profile.syl'] = str(native)
    (work / 'sources.json').write_text(json.dumps(paths, indent=2) + '\n')
    command = [os.environ.get('SYLC', 'sylc'), '.', '--top', 'Parallax', '--param', f'LQ={lq}', '--param', f'SQ={sq}',
               '--source-map', 'source-map.json', '--out', 'core.sv']
    subprocess.run(command, cwd=work, check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('config', type=Path, nargs='?')
    parser.add_argument('--assembly', type=Path)
    parser.add_argument('--native', type=Path)
    parser.add_argument('--dependency', action='append', default=[])
    parser.add_argument('--work', type=Path, required=True)
    args = parser.parse_args()
    try:
        install(args.config and args.config.resolve(), args.work.resolve(),
                args.assembly and args.assembly.resolve(),
                args.native and args.native.resolve(), args.dependency)
    except (KeyError, ValueError, OSError, subprocess.CalledProcessError) as exc:
        parser.error(f'{args.config}: {exc}')
