#!/usr/bin/env python3
"""Fault injection in temporary Syl sources. A build failure is not a kill."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import test_priv as driver


def reject(tmp, *params, expected):
    cmd = [os.getenv('SYLC', 'sylc'), '--package-root', driver.LAB, '--top', 'Priv',
           driver.SRC/'priv.syl', '--out', tmp/'test.sv']
    for p in params:
        cmd.extend(('--param', p))
    # This sylc lowers compile_error to a generated initial $error. Icarus
    # reports it on stdout even when the simulator exits with status zero.
    subprocess.run(cmd, check=True)
    subprocess.run(['iverilog', '-g2012', '-s', 'Priv', '-o', 'invalid', 'test.sv'],
                   cwd=tmp, check=True)
    result = subprocess.run(['vvp', 'invalid'], cwd=tmp, capture_output=True, text=True)
    if 'ERROR:' not in result.stdout or expected not in result.stdout:
        raise AssertionError(result.stdout + result.stderr)
    print(f'time-zero configuration error for {params}')


def mutate(tmp, file, old, new):
    path = driver.SRC/file
    source = path.read_text()
    assert source.count(old) == 1
    path.write_text(source.replace(old, new))
    try:
        driver.run(tmp, 64, 1977, True)
    except AssertionError as e:
        if 'vector' not in str(e):
            raise
        print(f'{file}: {old!r} killed by {str(e).split(", tx=")[0]}')
    else:
        raise AssertionError(f'survivor {old!r}')
    finally:
        path.write_text(source)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        reject(tmp, 'X=16', expected='Priv requires RV32 or RV64')
        reject(tmp, 'F=false', 'D=true', expected='D requires F')
        local = tmp/'cores/privileged'
        shutil.copytree(driver.SRC, local)
        driver.SRC = local
        driver.LAB = tmp
        mutate(tmp, 'priv.syl', '(level >= csr[9:8])', '(level >= 0)')
        mutate(tmp, 'priv.syl', 'requests[11] => 11', 'requests[11] => 7')
        mutate(tmp, 'priv.syl', 'commit and (op != 0) and wants_write', 'commit and (op != 0)')
        mutate(tmp, 'pmp.syl', 'current[7] or (top[7] and (top[4:3] eq 1))', 'current[7]')
        mutate(tmp, 'pmp.syl', '(first >= lo) and (last <= hi)', '(first <= hi)')
        mutate(tmp, 'doorbell.syl', 'command and write', 'command')
