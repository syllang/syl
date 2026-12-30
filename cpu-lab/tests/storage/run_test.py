"""Run from any directory. Requires Syl, Icarus and optionally Yosys."""
import argparse
import os
import sys
import tempfile

from ram_test import ram
from replay_test import HERE, LAB, SRC, SYLC, run
from rf_test import registers
from table_test import tables


def invalid():
    for tool, source, top, flags, diagnostic in (
        ('check', HERE/'double_write_test.syl', 'DoubleWriteTest', [],
         'E_MIDDLE_DUPLICATE_MEM_WRITE_PORT'),
        ('sim', SRC/'banks.syl', 'StorageRam', ['--param', 'MODE=3'], 'StorageRam MODE'),
        ('sim', SRC/'table.syl', 'DualTable', ['--param', 'POLICY=3'], 'IndexedUpdate requires POLICY'),
    ):
        run(SYLC, tool, source, '--package-root', LAB, '--top', top, *flags, reject=diagnostic)
        print('Rejected', diagnostic, flush=True)


def dma(seed):
    # Explicit source root also works with the pre-integration compiler.
    os.environ["SYL_STD_ROOT"] = str(LAB.parent / "examples/std")
    for policy in ('rr', 'fixed'):
        print(run(sys.executable, LAB/'tests/dma/dma_test.py',
                  '--source', HERE/'dma_selection_test.syl', '--top', 'DmaSelectionTest',
                  '--channels', '4', '--latency', '3', '--policy', policy,
                  '--seed', str(seed), '--package-root', LAB), end='', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seed', type=int, default=20261230)
    parser.add_argument('--synth', action='store_true')
    parser.add_argument('--only', choices=['registers', 'tables', 'ram', 'dma', 'invalid'])
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        old = os.getcwd()
        try:
            os.chdir(work)
            if args.only in (None, 'invalid'):
                invalid()
            for test in (registers, tables, ram):
                if args.only in (None, test.__name__):
                    test(args.seed, args.synth)
            if args.only in (None, 'dma'):
                dma(args.seed)
        finally:
            os.chdir(old)


if __name__ == '__main__':
    main()
