"""Move an opcode to a secondary map independently of the primary map."""
import argparse
from pathlib import Path
import shutil
import tempfile

from v0_test import LAB, Sim, addi, reg


def exercise(sim, primary):
    sim.cycle(rst=1)
    o = sim.cycle(v0=1, insn0=addi(1, 0, 255), v1=1, insn1=addi(2, 0, 1))
    assert o['take1']
    assert sim.cycle()['data'] == 255
    assert sim.cycle()['data'] == 1
    # Only the second lane can decode the new opcode. A second independent
    # instruction must not be granted that same lane.
    custom = reg(0x2b, 3, 1, 2)
    o = sim.cycle(v0=1, insn0=custom, v1=1, insn1=addi(4, 0, 5))
    assert o['take0'] and not o['take1']
    o = sim.cycle(v0=1, insn0=addi(4, 0, 5))
    assert o['retire'] and not o['trap'] and o['rd'] == 3 and o['data'] == 0, o
    assert o['take0']
    assert sim.cycle()['data'] == 5
    assert sim.cycle(v0=1, insn0=reg(0xb, 5, 1, 2))['take0']
    o = sim.cycle()
    assert o['retire'] and o['trap'] == (not primary), o


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sylc', default='sylc')
    parser.add_argument('--lab', type=Path, default=LAB)
    parser.add_argument('--manual', type=Path, default=LAB/'manual')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='route_') as tmp:
        root = Path(tmp)
        for path in ('packages/mul', 'packages/storage', 'cores/lsu', 'extensions'):
            shutil.copytree(args.lab/path, root/path)
        shutil.copytree(LAB/'cores/inorder', root/'cores/inorder')
        (root/'bindings').mkdir()
        shutil.copyfile(args.manual/'bindings/v11.syl', root/'bindings/v11.syl')
        binding = (args.manual/'bindings/v0.syl').read_text()
        match = 'is_add4(insn1)'
        assert binding.count(match) == 1
        (root/'bindings/v0.syl').write_text(
            binding.replace(match, 'secondary_op(insn1)') +
            '\nmap secondary_op(w: UInt<32>) -> Bit = (w and 0xfe00707f) eq 0x2b\n')
        args.bindings_root = args.cwd = root
        for top in ('V0', 'V11'):
            args.top = top
            args.source = f'cores/inorder/{top.lower()}.syl'
            for primary in (False, True):
                sim = Sim(args, dict(ADD0=primary, ADD1=True), f'{top}_{primary}')
                try:
                    exercise(sim, primary)
                    print(top, 'ADD0', primary, 'passed')
                finally:
                    sim.close()


if __name__ == '__main__':
    main()
