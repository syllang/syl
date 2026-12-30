"""Check the P-A package through rename, issue, wakeup, bypass and retirement."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from recovery_test import Machine, check, replay
from pin_test import checked_driver, check_row


@checked_driver
def drive(words):
    yield dict(rst=1)
    pos = 0
    for _ in range(100):
        pins = dict(advance=1)
        for i in (0, 1):
            if pos + i < len(words):
                pins[f'pc{i}'] = (pos + i) * 4
                pins[f'valid{i}'] = 1
                pins[f'insn{i}'] = words[pos + i]
        row = yield pins
        p = row['pre']
        if p['redirect']:
            pos = p['target'] // 4
        elif pos == len(words) and p['empty']:
            return
        else:
            pos += sum(pins.get(f'valid{i}', 0) and p[f'ready{i}'] for i in (0, 1))


def verify(trace, words):
    # Invoke Q's ordinary LA XOR semantics with the identical register fields.
    def extra(w):
        return w & 0xffff8000 == 0xfc020000

    model = Machine('la32r', [(0x00158000 | (w & 0x7fff)) if extra(w) else w
                             for w in words], fx=True)
    live, completed = {}, {}
    count = writes = bypass = 0
    for row in trace[1:]:
        check_row(row)
        t, p, pins = row['cycle'], row['pre'], row['drive']
        if p['redirect']:
            live.clear()
            completed.clear()
        for i in (0, 1):
            if pins[f'valid{i}'] and p[f'ready{i}']:
                live[p[f'token{i}']] = pins[f'pc{i}']
        if p['wb']:
            tag = p['wb_tag']
            pc = live[tag]
            if extra(words[pc // 4]):
                check(p['wake'] == (words[pc // 4] & 31 != 0), 'wakeup', row)
                completed[tag] = p['wb_value']
                if p['issue'] and live[p['issue_tag']] == pc + 4:
                    bypass += 1
        for i in (0, 1):
            if not p[f'commit{i}']:
                continue
            token = p[f'tag{i}']
            expected = model.step()
            pc = live.pop(token)
            check(expected['pc'] == pc == p[f'retire_pc{i}'] and
                  p[f'retire_insn{i}'] == words[pc // 4], 'identity', row)
            rd, data = p[f'rd{i}'], p[f'data{i}']
            check(expected['gpr'] == ([rd, data] if rd else None), 'write', row)
            if extra(words[pc // 4]):
                check(completed.pop(token) == data, 'extension result lost', row)
                writes += int(rd != 0)
            count += 1
    check(count == len(words) - 2 and writes == 4 and not live and p['empty'], 'drain', count)
    return dict(retired=count, extension_writes=writes, concurrent_consumer=bypass)


if __name__ == '__main__':
    replay([0x0283fc01, 0x02800c02, 0xfc020823, 0x00100864, 0xfc000825,
            0xfc020ca6, 0xfc020cc6, 0x001c18c7, 0xfc0208e0, 0x54000c00,
            0xfc020821, 0xfc010021, 0xfc021c28, 0x00102109], drive, verify)
