"""Isolate the SLL.W exception without altering either pinned reference."""

from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory


def rerun(profile, root, soc, commits):
    script = Path(__file__).resolve().parents[1] / 'reference_p' / 'run_test.py'
    spec = spec_from_file_location('reference_p_test', script)
    rp = module_from_spec(spec)
    spec.loader.exec_module(rp)
    work = root / 'sll_control' / profile
    with TemporaryDirectory(dir=root) as scratch:
        src = Path(scratch)
        for init in [*soc.glob('*.bin'), soc / 'UartAxiController.v']:
            (src / init.name).symlink_to(init)
        text = (soc / 'CoreNSCSCC.v').read_text()
        expression = 'io_decodedUop_shiftCtrl_valid = (((((is_srl_w'
        if text.count(expression) != 1:
            raise ValueError('unexpected reference shift enable')
        fixed = text.replace(expression, expression.replace('= ', '= is_sll_w || '))
        (src / 'CoreNSCSCC.v').write_text(fixed)
        metadata = rp.compile_core(profile, src, work)
    image = work / 'image.hex'
    shutil.copyfile(root / 'upstream' / profile / 'image.hex', image)
    events = rp.simulate(work, 3000, len(image.read_text().splitlines()), 'trace.txt', queues=False)
    actual = [row for row in events if row[0] == 'COMMIT']
    if len(actual) < len(commits):
        raise ValueError('control stopped early')
    for n, (_, step) in enumerate(commits):
        _, _, pc, rd, value, _, _, fault = actual[n]
        if (step.pc, step.rd, step.data, step.fault) != (int(pc, 16), int(rd), int(value, 16), int(fault)):
            raise ValueError(('control mismatch', profile, n, step, actual[n]))
    metadata.update(compared=len(commits), experiment='OR is_sll_w into shiftCtrl.valid')
    (work / 'summary.json').write_text(json.dumps(metadata, indent=2) + '\n')
