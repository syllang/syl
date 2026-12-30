"""Isolate a write response lost during the pinned reference's SQ recovery.

Run separately from normal verification. The control is a disposable copy,
never a replacement for the unmodified upstream baseline.
"""

import argparse
from hashlib import sha256
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import re
import struct
from tempfile import TemporaryDirectory


script = Path(__file__).resolve().parents[1] / 'reference_p' / 'run_test.py'
spec = spec_from_file_location('reference_p_test', script)
rp = module_from_spec(spec)
spec.loader.exec_module(rp)

PREFIX = 'StoreRingBufferPlugin_logic_'
PROBES = [
    'storage_freePtrReg', 'storage_isFull', 'pop_write_logic_headSlot_waitRsp',
    'slotsNext_3_waitRsp', 'flush_pipeline_latched_slotsNext_3_waitRsp',
    'flush_pipeline_isApplying', 'doPop',
]


def experiment(profile, soc, root, preserve, gate_zero):
    work = root / profile / ('p0' if gate_zero else 'preserve' if preserve else 'baseline')
    with TemporaryDirectory(dir=root) as scratch:
        src = Path(scratch)
        for init in [*soc.glob('*.bin'), soc / 'UartAxiController.v']:
            (src / init.name).symlink_to(init)
        raw = (soc / 'CoreNSCSCC.v').read_bytes()
        text = raw.decode()
        if preserve:
            # Recovery still owns the valid bits and pointers. The current
            # response updates waitRsp, even on the snapshot-apply edge.
            text, count = re.subn(
                r'(StoreRingBufferPlugin_logic_storage_slotsReg_\d+_waitRsp <= '
                r'StoreRingBufferPlugin_logic_)flush_pipeline_latched_(slotsNext_\d+_waitRsp;)',
                r'\1\2', text)
            rp.require(count == {'rtl': 8, 'scala': 16}[profile], count)
        if gate_zero:
            enable = 'assign AguPlugin_logic_bypassFlow_valid = io_output_combStage_stage_valid;'
            rp.require(text.count(enable) == 1, 'AGU bypass enable changed')
            text = text.replace(enable, enable[:-1] +
                                ' && (AguPlugin_logic_bypassFlow_payload_physRegIdx != 0);')
        monitor = ('always @(posedge clk) if (!reset) $display("QUEUE' +
                   ' %d' * len(PROBES) + '",' + ','.join(PREFIX + name for name in PROBES) + ');\n')
        monitor += """
always @(posedge clk) if (!reset && LsuEU_LsuEuPlugin_hw_aguPort_output_valid &&
    LsuEU_LsuEuPlugin_hw_aguPort_output_payload_isStore &&
    LsuEU_LsuEuPlugin_hw_aguPort_output_payload_storeData != 0)
    $display("QUEUE BYPASS %h %h %h %h %h %h",
        LsuEU_LsuEuPlugin_hw_aguPort_output_payload_storeData,
        _zz_when_AddressGenerationUnit_l226, AguPlugin_logic_bypassFlow_valid,
        AguPlugin_logic_bypassFlow_payload_physRegIdx,
        AguPlugin_logic_bypassFlow_payload_physRegData,
        _zz_LsuEU_LsuEuPlugin_hw_aguPort_output_payload_storeData);
"""
        pos = text.index('endmodule')
        (src / 'CoreNSCSCC.v').write_text(text[:pos] + monitor + text[pos:])
        info = rp.compile_core(profile, src, work)
    info['original_sha256'] = sha256(raw).hexdigest()
    info['probes'] = PROBES
    # Same eight-instruction loop as the P3s SRAM reproducer with five
    # clear iterations. The padding follows the RP test environment.
    words = [0x1500fe0c, 0x0280518d, 0x5800118d, 0x29800180,
             0x0280118c, 0x53fff7ff, 0x29800180, 0x53ffffff]
    (work / 'loop.bin').write_bytes(struct.pack('<8I', *words))
    (work / 'image.hex').write_text(''.join(f'{v:08x}\n' for v in words + [0x50000000]*64))
    trace = rp.simulate(work, 1400, 72, 'trace.txt', queues=False)
    probes = [row[1:] for row in trace if row[0] == 'QUEUE' and row[1] != 'BYPASS']
    forwarding = [row[2:] for row in trace if row[:2] == ['QUEUE', 'BYPASS']]
    rp.require(len(probes) == 1400, len(probes))
    # Head 3 has a response clearing waitRsp, but the old snapshot still
    # says "waiting". Only the control pops the head on the following cycle.
    overlaps = [n for n, row in enumerate(probes)
                if row == ['3', '0', '1', '0', '1', '1', '0']]
    rp.require(len(overlaps) == 1, overlaps)
    cycle = overlaps[0]
    following = probes[cycle + 1]
    rp.require((following[2], following[6]) == (('0', '1') if preserve else ('1', '0')), following)
    commits = [row for row in trace if row[0] == 'COMMIT']
    stores = [row for row in trace if row[0] == 'STORE']
    addresses = sorted({int(row[2], 16) for row in stores})
    bad = [row for row in stores if row[3:] != ['f', '00000000']]
    print('bad data', profile, work.name, len(bad), bad[:1], len(forwarding), forwarding[:1])
    if gate_zero or not preserve:
        rp.require(not bad, bad[:1])
    if preserve and not gate_zero:
        # A single SRAM write is sampled over several adjacent edges.
        rp.require(bad and all(row[2:] == ['807f0014', 'f', '80000018'] for row in bad), bad[:1])
        rp.require(['80000018', '00', '1', '00', '80000018', '00000000'] in forwarding,
                   forwarding[:1])
    if gate_zero:
        rp.require(not forwarding, forwarding[:1])
    info.update(bad_writes=bad, bypass_samples=forwarding[:3])
    rp.require(addresses == [0x807f0000 + 4*i for i in range(6 if preserve else 4)], addresses)
    rp.require((int(commits[-1][1]) > 1300) == preserve, commits[-1])
    info.update(overlap=cycle, after=following, last_commit=commits[-1], last_store=stores[-1])
    (work / 'summary.json').write_text(json.dumps(info, indent=2) + '\n')
    print(profile, work.name, cycle, following, commits[-1], stores[-1])


if __name__ == '__main__':
    p = argparse.ArgumentParser()
    p.add_argument('--limi', required=True, type=Path)
    p.add_argument('--scala', required=True, type=Path)
    p.add_argument('--work', required=True, type=Path)
    args = p.parse_args()
    rp.gen.verify(args.limi.resolve())
    args.work.mkdir(parents=True)
    for name, source in [('rtl', args.limi.resolve()/'soc'), ('scala', args.scala.resolve())]:
        for preserve, gate in [(False, False), (True, False), (True, True)]:
            experiment(name, source, args.work.resolve(), preserve, gate)
