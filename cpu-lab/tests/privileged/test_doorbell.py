#!/usr/bin/env python3
"""Observe the custom CSR's effect on a live Sv39 translation."""
from pathlib import Path
import tempfile
from test_stream import HERE, run, simulate


def check(rows, enabled):
    faults = [(r[8], r[9]) for r in rows if r[6]]
    changes = {r[4]: r[5] for r in rows if r[4]}
    if enabled:
        assert faults == [(13, 0x5000)], faults
        assert [changes[i] for i in (10, 11, 12, 13, 18, 19)] == [0x1234, 0, 0x1234, 1, 13, 0x5000]
        assert 14 not in changes
    else:
        assert faults == [(2, 0x7c00d073)], faults
        assert changes[18] == 2 and changes[19] == 0x7c00d073
        assert not any(r[1] == 1 for r in rows)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        run('clang', '--target=riscv64', '-fuse-ld=lld', '-march=rv64ima_zicsr',
            '-mabi=lp64', '-nostdlib', '-Wl,-Ttext=0x80000000,--oformat=binary',
            '-o', 'test.bin', HERE/'test_doorbell.S', cwd=tmp)
        image = (tmp/'test.bin').read_bytes()
        (tmp/'test_image.hex').write_text(image.ljust(65536, b'\0').hex(' '))
        for enable in (True, False):
            for cache in (True, False):
                check(simulate(tmp, cache, False, ext=enable), enable)
                print(f'CACHE={cache} EXT={enable} verified')
