"""Check SystemCore lock selection without compiling or running a model."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
import verify_inputs as inputs


class Checkout(unittest.TestCase):
    def test_checkout(self):
        self.assertTrue(inputs.check_rtl(HERE.parent))
        with self.assertRaises((ValueError, FileNotFoundError)):
            inputs.check_rtl(HERE.parent, 'v2')
        self.assertEqual(inputs.digest(HERE / 'rtl-v2.sha256'),
                         'b74603f0e5f7a148c64be5dcaeec82e514c5967f6d61dffbbc3c98e8cfb59823')


class Profiles(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        lock_dir = patch.object(inputs, 'HERE', self.root)
        lock_dir.start()
        self.addCleanup(lock_dir.stop)
        self.top = 'cores/privileged/system.syl'
        self.dep = 'cores/data.syl'
        self.write(self.top, 'use cores.data.Data\n')
        self.write(self.dep, 'Data\n')
        self.write('spare.syl', 'unused\n')
        self.write('image', 'test')
        self.pin('images.sha256', 'image')
        self.pin('rtl.sha256', self.top, self.dep)
        self.pin('rtl-v2.sha256', self.top, self.dep, 'spare.syl')

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_text(text)

    def pin(self, lock, *names):
        self.write(lock, ''.join(f'{inputs.digest(self.root / n)}  {n}\n' for n in names))

    def test_default_and_explicit_locks(self):
        normal = inputs.verify(self.root, self.root)
        self.assertEqual(normal, inputs.verify(self.root, self.root, 'w4'))
        self.assertEqual(set(normal['rtl']), {self.top, self.dep})
        self.assertIn('spare.syl', inputs.verify(self.root, self.root, 'v2')['rtl'])
        self.write('spare.syl', 'changed')
        with self.assertRaises(ValueError):
            inputs.verify(self.root, self.root, 'v2')
        self.assertEqual(normal, inputs.verify(self.root, self.root))

    def test_wrong_source_and_missing_input(self):
        self.write(self.dep, 'data\n')
        with self.assertRaises(ValueError):
            inputs.check_rtl(self.root)
        (self.root / self.dep).unlink()
        with self.assertRaises(FileNotFoundError):
            inputs.check_rtl(self.root)

    def test_wrong_closure_with_valid_hashes(self):
        for paths, message in [
                ([self.top, 'spare.syl'], 'unlisted'),
                ([self.top, self.dep, 'spare.syl'], 'unreachable'),
                ([self.top, self.dep, self.dep], 'duplicate')]:
            with self.subTest(paths=paths):
                self.pin('rtl.sha256', *paths)
                with self.assertRaisesRegex(ValueError, message):
                    inputs.check_rtl(self.root)

    def test_unknown_import(self):
        self.write(self.top, 'use cores.data.*\n')
        self.pin('rtl.sha256', self.top, self.dep)
        with self.assertRaisesRegex(ValueError, 'unsupported import'):
            inputs.check_rtl(self.root)

    def test_cli_rejects_unknown_profile(self):
        for script, args in [('verify_inputs.py', []), ('build_verilator.py', ['true', 'v2'])]:
            with self.subTest(script=script):
                result = subprocess.run([sys.executable, '-B', HERE / script,
                                         self.root, self.root, *args, '--rtl-profile', 'auto'],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn('invalid choice', result.stderr)


if __name__ == '__main__':
    unittest.main()
