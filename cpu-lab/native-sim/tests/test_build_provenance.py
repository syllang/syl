"""Exercise command accounting and PGO retention with stubbed child processes."""
import argparse
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_verilator as builder


class BuildTests(unittest.TestCase):
    def stage(self, variant, corrupt=False):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        target = root / 'model'
        obj = target / 'rtl/obj_dir'
        exe = obj / 'VSystemCore'
        for name in ('firmware.bin', 'Image', 'board.dtb', 'rootfs.cpio'):
            (root / name).write_bytes(name.encode())

        def run(cmd, **kwargs):
            if 'build' in cmd:
                obj.mkdir(parents=True)
            elif cmd[0] == 'make':
                if any('-fprofile-generate' in arg for arg in cmd):
                    exe.write_bytes(b'train')
                    (obj / 'train.o').touch()
                else:
                    self.assertFalse(exe.exists() or (obj / 'train.o').exists())
                    exe.write_bytes(b'final')
            elif cmd[0] == str(exe):
                if corrupt:
                    exe.write_bytes(b'altered')
                (target / 'training').mkdir()
                (target / 'training/summary.json').write_text('{"finished":true,"shutdown":21845}')
                (target / 'profiles/one.gcda').touch()
            return argparse.Namespace(returncode=0)

        args = argparse.Namespace(cpu_lab=builder.HERE.parent, build=target, variant=variant,
                                  cache='true', rtl_profile='w4')
        with patch.dict(os.environ, SYLC=sys.executable, SIM_TRAIN_IMAGES=str(root)), \
             patch.object(builder.subprocess, 'run', run), \
             patch.object(builder.subprocess, 'check_output', return_value='g++\n-Os\n'):
            builder.build(args)
        doc = json.loads((target / 'manifest.json').read_text())
        self.assertEqual(len(doc['commands']), len(doc['command_ns']))
        self.assertTrue(all(t >= 0 for t in doc['command_ns']))
        self.assertEqual(doc['rtl_profile'], 'w4')
        self.assertEqual(builder.digest(exe), doc['executable_sha256'])
        return doc, target / 'instrumented-VSystemCore'

    def test_pgo_only(self):
        doc, trained = self.stage('pgo')
        self.assertEqual(len(doc['commands']), 5)
        self.assertEqual(trained.read_bytes(), b'train')
        self.assertEqual(builder.digest(trained), doc['training']['executable_sha256'])
        self.assertNotEqual(builder.digest(trained), doc['executable_sha256'])

    def test_regular_build(self):
        doc, trained = self.stage('v2')
        self.assertEqual(len(doc['commands']), 3)
        self.assertIsNone(doc['training'])
        self.assertFalse(trained.exists())

    def test_changed_binary(self):
        with self.assertRaisesRegex(ValueError, 'instrumented binary changed'):
            self.stage('pgo', corrupt=True)


if __name__ == '__main__':
    unittest.main()
