"""Inject invalid observations at the same boundary as the P/P0 CPU tests."""
from copy import deepcopy
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from closure_test import hazards
from pin_test import check_row, replay_sv, stimulus
from sim import number


def sample():
    p = dict.fromkeys(('issue issue_mul wb wake redirect empty cmd_valid0 cmd_valid1 count0 '
                       'count1 commit0 commit1 ready0 ready1 cmd_valid rsp_ready drained '
                       'store_error consumed trap store0').split(), 0)
    return dict(cycle=1, drive=dict(valid0=1, valid1=1, rsp_valid=0), pre=p, post=p.copy())


class Pins(unittest.TestCase):
    def test_public_instruction_counterexamples(self):
        # Both concrete choices of the source register or CFU selector are legal.
        # Neither unknown value may reach the integer encoder, even when stalled.
        for word, bit in [(0x02800000, 5), (0xfc010000, 15)]:
            for i in (0, 1):
                for symbol in 'xXzZ':
                    text = list(f'{word:032b}')
                    text[31-bit] = symbol
                    pins = {f'valid{i}': 1, f'insn{i}': ''.join(text)}
                    with self.assertRaisesRegex(AssertionError, f'insn{i}'):
                        stimulus(pins, 2)
                    for n in (0, 1):
                        pins[f'insn{i}'] = word | n << bit
                        self.assertEqual(stimulus(pins, 2), pins)

    def test_input_types(self):
        for key in ('pc0', 'pc1', 'rsp_data', 'rsp_err', 'valid0', 'valid1',
                    'cmd_ready', 'local_reset1', 'rst'):
            for bad in ('x', 'X', 'z', 'Z', '1', True, -1):
                pins = dict(valid0=1, valid1=1, rsp_valid=1)
                pins[key] = bad
                with self.assertRaisesRegex(AssertionError, key):
                    stimulus(pins, 2)

    def test_real_driver_rejects_unknown_before_branching(self):
        for phase in ('pre', 'post'):
            for key in ('ready1', 'issue', 'wb', 'commit0', 'empty', 'cmd_valid0'):
                for unknown in ('X', 'z'):
                    driver = hazards(0)
                    self.assertEqual(next(driver), dict(rst=1))
                    reset = sample()
                    reset.update(cycle=0, drive=dict(rst=1), pre={})
                    drive = driver.send(reset)
                    row = sample()
                    row['drive'] = drive
                    row['pre']['ready1'] = 1
                    row['pre']['token1'] = 1
                    row[phase][key] = number(unknown)
                    with self.assertRaisesRegex(AssertionError, key):
                        driver.send(row)

    def test_equal_unknowns_and_rtl_only(self):
        for phase in ('pre', 'post'):
            for key in ('issue', 'wb', 'cmd_valid', 'wake', 'rsp_ready', 'store0'):
                for bad in ('x', 'Z', '0', False, 2):
                    rtl = sample()
                    rtl[phase][key] = bad
                    with patch('sim.replay_sv', return_value=[rtl]):
                        for ref in (deepcopy(rtl), sample()):
                            with self.assertRaisesRegex(AssertionError, key):
                                replay_sv(None, 'P', [], [ref])

    def test_active_payloads(self):
        for controls, keys in [
            (dict(ready0=1), ['token0']), (dict(issue=1), ['issue_tag']),
            (dict(wb=1), ['wb_tag', 'wb_value']), (dict(redirect=1), ['target']),
            (dict(commit1=1), ['tag1', 'retire_insn1', 'retire_pc1', 'next_pc1', 'rd1', 'data1']),
            (dict(store0=1), ['store_addr', 'store_mask', 'store_data']),
            (dict(cmd_valid=1), ['cmd_write', 'cmd_addr', 'cmd_mask', 'cmd_data']),
        ]:
            for key in keys:
                row = sample()
                row['post'].update(controls, **dict.fromkeys(keys, 0))
                row['post'][key] = '0x01'
                with self.assertRaisesRegex(AssertionError, key):
                    check_row(row)

    def test_idle_dont_care_and_reset_boundary(self):
        idle = sample()
        idle['drive'].update(valid0=0, valid1=0, insn0='X', pc1='z', rsp_data='x', rsp_err='Z')
        idle['pre'].update(ready0='x', ready1='z', issue_tag='x', wb_value='x', data1='x',
                           target='Z', cmd_data='z', store_addr='x')
        check_row(idle)
        idle.update(cycle=0, drive=dict(rst=1), pre={'issue': 'x'})
        check_row(idle)
        idle['post']['issue'] = 'x'
        with self.assertRaisesRegex(AssertionError, 'issue'):
            check_row(idle)


if __name__ == '__main__':
    unittest.main()
