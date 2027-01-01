#!/usr/bin/env python3
"""Exercise real board faults in an isolated build of the integrated commit."""
import argparse
import json
import os
from pathlib import Path
import re
import struct
import subprocess

from test_accept import CHUNK, check_images, chunks, records, require, sha
from test_replay import HERE, first_diff, replay, run


def fault_build(root):
    repo = HERE.parents[1]
    src = root / 'source'
    src.mkdir()
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
    (root / 'revision.txt').write_text(revision + '\n')
    # Use only tracked sources. No changes to the original tree or benchmark binaries.
    with subprocess.Popen(['git', 'archive', revision], cwd=repo, stdout=subprocess.PIPE) as archive:
        subprocess.run(['tar', '-x', '-C', src], stdin=archive.stdout, check=True)
        require(archive.wait() == 0, 'could not export integration commit')
    board = src / 'cpu-lab/native-sim/src/main.rs'
    text = board.read_text()
    replacements = {
        'let ticks = tick_count;': '''let fault = std::env::var("TEST_FAULT").unwrap_or_default();
        let ticks = tick_count + u64::from(!s.has_aot_batch() && fault == "timer" && cycle >= 65539);''',
        'let (value, error) = board.respond(a, ticks);': '''let (value, error) = board.respond(a, ticks);
            let value = value ^ u64::from(!s.has_aot_batch() && fault == "read" && !a.store && a.addr == BASE);''',
        'board.commit(a);': '''board.commit(a);
                if fault == "duplicate" && a.addr == 0x1000_0000 {board.commit(a);}''',
    }
    for line, replacement in replacements.items():
        require(text.count(line) == 1, f'injection point changed: {line}')
        text = text.replace(line, replacement)
    board.write_text(text)

    # Inject TEST_FAULT hooks and C-batch fast-edge witness logging ONLY into
    # the isolated mutant's fused C kernel (`syl_run_v1`) and `run_batch_v1`
    # entry. In fused mode (`s.has_aot_batch()`), `read` and `timer` faults are
    # injected solely inside C `syl_run_core` (never scalar fallback).
    step_rs = src / 'crates/syl_sim/src/jit_cpu/step.rs'
    step_text = step_rs.read_text()
    step_replacements = {
        '        io[23] = u64::MAX;': '''        io[23] = u64::MAX;
        io[25] = match std::env::var("TEST_FAULT").unwrap_or_default().as_str() {
            "timer" => 1,
            "read" => 2,
            _ => 0,
        };''',
        '        let done = io[3];': '''        let done = io[3];
        eprintln!("batch_witness start={} done={} rc={} fault_mask={}", io[2], done, rc, io[26]);''',
    }
    for anchor, repl in step_replacements.items():
        require(step_text.count(anchor) == 1, f'step.rs fault anchor changed: {anchor}')
        step_text = step_text.replace(anchor, repl)
    step_rs.write_text(step_text)

    batch_rs = src / 'crates/syl_sim/src/jit_cpu/step/aot/batch.rs'
    batch_text = batch_rs.read_text()
    batch_replacements = {
        'writeln!(out, "    const U start=io[2], cmp=io[4];").unwrap();':
            'writeln!(out, "    const U start=io[2], cmp=io[4], fault=io[25];").unwrap();',
        'writeln!(out, "        const U ticks=tick_q;").unwrap();':
            'writeln!(out, "        const U ticks=tick_q + (U)(fault == 1 && c >= 65539ULL);").unwrap();',
        '"        const U response=valid ? (store ? 0 : syl_ram_get(ram, off, len, n)) : cur_rdata;"':
            '"        const U response=valid ? (store ? 0 : syl_ram_get(ram, off, len, n) ^ (U)(fault == 2 && !store && !off)) : cur_rdata;"',
        '"        cur_ticks=ticks; cur_irq=irq; cur_rdata=response; cur_err=error;"':
            '"        io[26] |= (U)(fault == 1 && c == 65539ULL) | ((U)(fault == 2 && valid && !store && !off) << 1); cur_ticks=ticks; cur_irq=irq; cur_rdata=response; cur_err=error;"',
    }
    for line, replacement in batch_replacements.items():
        require(batch_text.count(line) == 1, f'batch.rs fault anchor changed: {line}')
        batch_text = batch_text.replace(line, replacement)
    batch_rs.write_text(batch_text)

    target = root / 'target'
    with (root / 'build.log').open('wb') as log:
        subprocess.run(['cargo', 'build', '--locked', '--offline', '--release', '--target-dir',
                        target, '-p', 'syl-linux-board', '--features', 'aot'], cwd=src,
                       stdout=log, stderr=subprocess.STDOUT, check=True)
    return target / 'release/syl-linux-board'


def tiny_images(path, invalid=False):
    # Uart writes 'A', 'B', 'B', then shutdown. Consecutive same-value stores
    # must survive. The host supplies no CPU responses beyond normal devices.
    path.mkdir()
    words = [
        0x100000b7, 0x04100113, 0x00208023,  # lui x1,0x10000 / li x2,65 / sb x2,0(x1)
        0x04200113, 0x00208023, 0x00208023,
        0x001000b7, 0x00005137, 0x55510113, 0x0020a023,  # sw 0x5555
        0x0000006f,
    ]
    if invalid:
        words[2] = 0x00208223  # sb x2,4(x1), unmapped MMIO, never commit
    (path / 'firmware.bin').write_bytes(struct.pack(f'<{len(words)}I', *words))
    for name in ['Image', 'rootfs.cpio', 'board.dtb']:
        (path / name).write_bytes(b'\0')
    return path


def compare(paths, equal):
    result = subprocess.run(['python3', HERE / 'compare.py', *paths], capture_output=True, text=True)
    require(result.returncode == (0 if equal else 1), f'comparison status: {result}')
    result = json.loads(result.stdout)
    require(result['equal'] is equal, f'unexpected comparison: {result}')
    return result['differences']


def check_raw(path, summary):
    raw = (path / 'raw.bin').read_bytes()
    h = 0
    mask = (1 << 64) - 1
    blocks = [bytearray() for _ in range(0, summary['cycles'], CHUNK)]
    previous = (-1, -1)
    for row in records(raw):
        cycle, tag = row[:2]
        key = cycle, (0 if tag == 4 else tag)
        require(previous < key and (tag == 4 or cycle >= 4), f'wrong order {row}')
        previous = key
        for word in row:
            h = ((h << 7) & mask | h >> 57) ^ word
        h = (h * 0x9e3779b97f4a7c15) & mask
        blocks[cycle // CHUNK].extend(struct.pack(f'<{len(row)}Q', *row))
    require(h == summary['checksum'], 'rolling digest')
    require([sha(b) for b in blocks] == [row[2] for row in chunks(path, summary['cycles'])],
            'raw to chunk mismatch')
    return list(records(raw))


def exercise(output, images, commands, name, base_env=None):
    output.mkdir()
    limit = CHUNK + 32 if name == 'timer' else 512
    env = {**(base_env or {}), 'TEST_FAULT': name}
    paths = [output / 'verilator', output / 'mutant']
    window = (0, limit)
    reference = run(commands[0], images, paths[0], limit, window=window)
    rows = check_raw(paths[0], reference)
    if name in ('duplicate', 'truncate'):
        require(reference['finished'] and (paths[0] / 'uart.bin').read_bytes() == b'ABB', 'tiny boot')
    bad_limit = reference['cycles'] - 1 if name == 'truncate' else limit
    actual = run(commands[1], images, paths[1], bad_limit, window=window, extra_env=env)
    check_raw(paths[1], actual)
    differences = compare(paths, False)
    hot = [output / 'hot-verilator', output / 'hot-mutant']
    hot_env = {**env, 'SYL_BOARD_RESTART': '1'} if base_env and 'SYL_BOARD_AOT_DIR' in base_env else env
    for cmd, path, count, run_env, s in zip(commands, hot, (limit, bad_limit), (None, hot_env),
                                              (reference, actual)):
        measured = run(cmd, images, path, count, mode='hot', extra_env=run_env)
        require(measured['checksum'] == s['checksum'], 'hot/detail inconsistency')
    hot_diff = compare(hot, False)
    if name == 'duplicate':
        # A repeated device commit has no second CPU request. The UART itself
        # must detect the duplicate even when both bus traces are identical.
        require('uart' in differences and 'uart' in hot_diff and 'replay' not in differences,
                'missed repeated side effect')
        require((paths[1] / 'uart.bin').read_bytes() == b'AABBBB', 'duplicate not injected')
        diff = dict(cycle=next(r[0] for r in rows if r[1:3] == (1, 0x10000000)), field='UART')
    else:
        diff = replay(commands, images, paths, output, (None, env))
        observed = first_diff(*[(p / 'raw.bin').read_bytes() for p in paths])
        require(diff == observed and diff['cycle'] == differences['raw.bin']['cycle'], 'wrong replay')
        if name == 'timer':
            require(diff['field'] == 'missing/extra event' and diff['cycle'] == CHUNK + 3,
                    'timer fault location')
        elif name == 'read':
            require(diff['field'] == 'rdata' and diff['expected'][2] == 0x80000000,
                    'read fault location')
        else:
            require(diff['cycle'] == bad_limit and not actual['finished'], 'missing shutdown')
    (output / 'fault.json').write_text(json.dumps(dict(diff=diff, hot=hot_diff, detail=differences),
                                                   indent=2))
    print(name, diff, flush=True)


def invalid_store(output, images, commands, base_env=None):
    paths = [output / 'reference', output / 'candidate']
    for idx, (cmd, path) in enumerate(zip(commands, paths)):
        summary = run(cmd, images, path, 128, window=(0, 128),
                      extra_env=base_env if idx == 1 else None)
        rows = check_raw(path, summary)
        error = next(r for r in rows if r[1] == 1 and r[2] == 0x10000004)
        require(error[3:] == (1, 1, 65, 0, 1), f'invalid write response {error}')
        trap = next(r for r in rows if r[1] == 3)
        require(trap[0] >= error[0] and trap[4] == 7 and trap[6] == error[2],
                f'wrong fault propagation {trap}')
        require(not summary['writes'] and not (path / 'uart.bin').read_bytes(), 'write committed')
    compare(paths, True)


def check_native_summaries(root, engine, phase, expected_count):
    count = 0
    for path in sorted(root.rglob('summary.json')):
        s = json.loads(path.read_text())
        if s['engine'] == 'verilator':
            continue
        require(s['engine'] == engine, f'{path}: expected engine {engine}, got {s["engine"]}')
        require(s['phase'] == phase, f'{path}: expected phase {phase}, got {s["phase"]}')
        require(s['fallback'] is None, f'{path}: unexpected fallback {s["fallback"]}')
        require(s['jit_edges'] == s['cycles'], f'{path}: jit_edges mismatch')
        if engine == 'cpu-aot':
            require(s.get('aot_edges') == s['cycles'], f'{path}: aot_edges mismatch')
            require(s['jit_ns'] == 0, f'{path}: expected jit_ns == 0 for cpu-aot')
        count += 1
    require(count == expected_count,
            f'{root}: expected {expected_count} native summaries, got {count}')


def check_fused_witness(root, expected_count):
    pat = re.compile(r'^batch_witness start=(\d+) done=(\d+) rc=(\d+) fault_mask=(\d+)$', re.M)
    count = 0
    for path in sorted(root.rglob('summary.json')):
        s = json.loads(path.read_text())
        if s['engine'] == 'verilator':
            continue
        count += 1
        case_dir = path.parent
        name = case_dir.parent.name.split('-')[-1]
        stderr_text = (case_dir / 'stderr.log').read_text()
        rows = [tuple(map(int, m)) for m in pat.findall(stderr_text)]
        require(bool(rows), f'{case_dir}: missing C batch_witness lines (fell back to scalar?)')
        runs = []
        fast = slow = flags = 0
        for start, done, rc, mask in rows:
            if start == 4 and (fast + slow) > 0:
                runs.append((4 + fast + slow, fast, slow, flags))
                fast = slow = flags = 0
            require(start == 4 + fast + slow,
                    f'{case_dir}: witness gap start={start} expected={4 + fast + slow}')
            require(rc in (0, 1, 4), f'{case_dir}: unexpected batch rc={rc}')
            fast += done
            slow += int(rc == 1)
            flags |= mask
        runs.append((4 + fast + slow, fast, slow, flags))
        expected_runs = 1 + int(s['mode'] == 'hot')
        require(len(runs) == expected_runs and all(r == runs[0] for r in runs),
                f'{case_dir}: inconsistent fused witness runs={runs}')
        total_cycles, fast_edges, _, fault_mask = runs[0]
        require(fast_edges > 0, f'{case_dir}: zero C-batch fast edges')
        require(total_cycles == s['cycles'],
                f'{case_dir}: 4+fast+slow={total_cycles} != cycles={s["cycles"]}')
        expected_mask = {'timer': 1, 'read': 2}.get(name, 0)
        require(fault_mask == expected_mask,
                f'{case_dir}: fault_mask={fault_mask} expected={expected_mask} for {name}')
    require(count == expected_count,
            f'{root}: expected {expected_count} fused witness summaries, got {count}')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('cpu_lab', type=Path)
    p.add_argument('images', type=Path)
    p.add_argument('verilator_true', type=Path)
    p.add_argument('verilator_false', type=Path)
    p.add_argument('output', type=Path)
    a = p.parse_args()
    os.environ.pop('SYL_BOARD_AOT_DIR', None)
    root = a.output.resolve()
    root.mkdir(parents=True)
    aot_cache_scalar = root / 'aot-cache-scalar'
    aot_cache_scalar.mkdir(mode=0o700)
    aot_cache_scalar.chmod(0o700)
    aot_cache_fused = root / 'aot-cache-fused'
    aot_cache_fused.mkdir(mode=0o700)
    aot_cache_fused.chmod(0o700)
    check_images(a.images)
    mutant = fault_build(root)
    tiny = tiny_images(root / 'tiny')
    invalid = tiny_images(root / 'invalid', invalid=True)
    suites = [
        ('jit-requests', 'cpu-jit', 'requests', None),
        (
            'aot-full-scalar',
            'cpu-aot',
            'full',
            {'SYL_BOARD_AOT_DIR': str(aot_cache_scalar), 'SYL_BOARD_BATCH': 'off'},
        ),
        (
            'aot-full-fused',
            'cpu-aot',
            'full',
            {'SYL_BOARD_AOT_DIR': str(aot_cache_fused), 'SYL_BOARD_BATCH': 'v1'},
        ),
    ]
    for suite_name, engine, phase, base_env in suites:
        suite_root = root / suite_name
        suite_root.mkdir()
        for key, exe in [('true', a.verilator_true), ('false', a.verilator_false)]:
            cmds = [[exe], [mutant, a.cpu_lab, key, phase]]
            invalid_store(suite_root / f'{key}-invalid', invalid, cmds, base_env=base_env)
            for name, images in [('read', a.images), ('timer', a.images), ('duplicate', tiny),
                                 ('truncate', tiny)]:
                exercise(suite_root / f'{key}-{name}', images, cmds, name, base_env=base_env)
        check_native_summaries(suite_root, engine, phase, 24)
        if suite_name == 'aot-full-fused':
            check_fused_witness(suite_root, 24)
        print(f'{suite_name}: verified 24 native summaries ({engine}/{phase})', flush=True)


if __name__ == '__main__':
    main()
