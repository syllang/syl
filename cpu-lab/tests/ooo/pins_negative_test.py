"""Inject invalid observations at the same boundary as the P/P0 CPU tests."""
from copy import deepcopy
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from closure_test import hazards
from pin_test import P_INPUTS, P_OUTPUTS, check_row, check_trace, replay_sv, stimulus
from sim import number


def sample():
    p = dict.fromkeys(('issue issue_mul wb wake redirect empty cmd_valid0 cmd_valid1 count0 '
                       'count1 commit0 commit1 ready0 ready1 cmd_valid rsp_ready drained '
                       'store_error consumed trap store0').split(), 0)
    return dict(cycle=1, drive=dict(valid0=1, valid1=1, rsp_valid=0), pre=p, post=p.copy())


def record(cycle, model='P'):
    row = sample()
    row['cycle'] = cycle
    row['drive'] = dict.fromkeys(('rst valid0 valid1 advance cmd_ready0 cmd_ready1 '
                                  'respond0 respond1 local_reset0 local_reset1').split(), 0)
    row['drive']['rst'] = int(cycle == 0)
    if model == 'P':
        row['drive'].update(cmd_ready=0, rsp_valid=0)
    else:
        for phase in ('pre', 'post'):
            for key in P_OUTPUTS:
                row[phase].pop(key, None)
    return row


class Trace(unittest.TestCase):
    def test_missing_selectors_still_require_lsu_controls(self):
        row = record(0)
        row['post']['trap'] = 'x'
        del row['drive']['rsp_valid'], row['post']['cmd_valid']
        with self.assertRaisesRegex(AssertionError, 'cmd_valid'):
            check_trace([json.dumps(row)])
        # No single selector is trusted. The pre-reset sample may also
        # establish the port set, though its values are not checked.
        for phase, fields in [('drive', P_INPUTS), ('pre', P_OUTPUTS), ('post', P_OUTPUTS)]:
            for field in fields:
                row = record(0, 'P0')
                row[phase][field] = 0
                with self.assertRaisesRegex(AssertionError, 'invalid pin'):
                    check_row(row)

    def test_model_order_and_shape(self):
        for model, other in [('P0', 'P'), ('P', 'P0')]:
            first = json.dumps(record(0, model))
            self.assertEqual(check_trace([first], model), 1)
            with self.assertRaisesRegex(AssertionError, 'wrong model'):
                check_trace([first], other)
            with self.assertRaisesRegex(AssertionError, 'wrong model'):
                check_trace([first, json.dumps(record(1, other))])
            for t in (0, 2, True, 1.0):
                with self.assertRaisesRegex(AssertionError, 'cycle'):
                    check_trace([first, json.dumps(record(t, model))])
        with self.assertRaisesRegex(AssertionError, 'empty trace'):
            check_trace([])
        text = json.dumps(record(0)).replace('"trap": 0', '"trap": "x", "trap": 0')
        with self.assertRaisesRegex(AssertionError, 'duplicate'):
            check_trace([text])
        for phase, key, value in [('drive', 'validO', 0), ('post', 'ready0', {}),
                                  ('pre', 'trap', None), ('post', 'Ready0', 'x')]:
            row = record(0)
            row[phase][key] = value
            with self.assertRaises(AssertionError):
                check_trace([json.dumps(row)])
        for key in ('cycle', 'drive', 'pre', 'post'):
            row = record(0)
            del row[key]
            with self.assertRaisesRegex(AssertionError, 'row fields'):
                check_trace([json.dumps(row)])

    def test_installed_signature_and_commits(self):
        reset, live = record(0), record(1)
        for row in (reset, live):
            for phase in ('pre', 'post'):
                row[phase].update(operation0='x', operation1='Z')
        first = json.dumps(reset)
        for top in (None, 'P', 'PInstalled'):
            self.assertEqual(check_trace([first, json.dumps(live)], top), 2)
        for rows, top in [([first], 'P0'), ([json.dumps(record(0))], 'PInstalled'),
                          ([first, json.dumps(record(1))], 'P'),
                          ([json.dumps(record(0)), json.dumps(live)], None)]:
            with self.assertRaisesRegex(AssertionError, 'wrong model'):
                check_trace(rows, top)
        for phase in ('pre', 'post'):
            for i in (0, 1):
                key = f'operation{i}'
                partial = deepcopy(reset)
                del partial[phase][key]
                with self.assertRaisesRegex(AssertionError, 'operation pair'):
                    check_trace([json.dumps(partial)])
                active = deepcopy(live)
                pins = active[phase]
                pins[f'commit{i}'] = 1
                for field in ('tag', 'retire_pc', 'retire_insn', 'next_pc', 'rd', 'data'):
                    pins[f'{field}{i}'] = 0
                for bad in ('X', 'z', False, -1, 8):
                    pins[key] = bad
                    with self.assertRaisesRegex(AssertionError, key):
                        check_trace([first, json.dumps(active)])
                pins[key] = 6
                self.assertEqual(check_trace([first, json.dumps(active)]), 2)
        live['post']['operation2'] = 1
        with self.assertRaisesRegex(AssertionError, 'observation fields'):
            check_trace([first, json.dumps(live)])

    def test_sampled_inputs_and_sparse_drives(self):
        self.assertEqual(stimulus({'rst': 1}, 0), {'rst': 1})
        row = record(0)
        row['drive'].update(insn0='x', pc1='Z', rsp_data='z')
        row['post'].update(ready0='X', wb_value='z')
        self.assertEqual(check_trace([json.dumps(row)]), 1)
        for key in row['drive'].keys() - {'insn0', 'pc1', 'rsp_data'}:
            bad = deepcopy(row)
            del bad['drive'][key]
            with self.assertRaises(AssertionError):
                check_trace([json.dumps(bad)])
        for valid, missing in [('valid0', 'pc0'), ('valid1', 'insn1'), ('rsp_valid', 'rsp_err')]:
            bad = record(0)
            bad['drive'][valid] = 1
            with self.assertRaisesRegex(AssertionError, missing):
                check_trace([json.dumps(bad)])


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
