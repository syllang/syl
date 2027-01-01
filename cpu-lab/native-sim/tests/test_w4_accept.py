"""W4 provenance and independent trace checks without starting a runner."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
import test_accept as accept
from test_replay import check_w4_models


class W4Tests(unittest.TestCase):
    def test_models(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            sylc = root / 'sylc'
            sylc.write_bytes(b'tool')
            models = []
            for cache in [True, False]:
                build = root / str(cache)
                exe = build / 'rtl/obj_dir/VSystemCore'
                exe.parent.mkdir(parents=True)
                exe.write_bytes(str(cache).encode())
                models.append((cache, exe))
                doc = dict(cache=cache, engine='verilator', rtl_profile='w4', rtl={'a': 'h'},
                           executable_sha256=accept.sha(exe.read_bytes()),
                           sylc_sha256=accept.sha(sylc.read_bytes()),
                           runner_sha256=accept.sha((HERE / 'verilator.cpp').read_bytes()))
                manifest = build / 'manifest.json'
                manifest.write_text(json.dumps(doc))
            check_w4_models(models, {'a': 'h'}, sylc)
            for key, value in [('cache', True), ('rtl_profile', 'v2'), ('rtl', {'b': 'h'}),
                               ('executable_sha256', ''), ('runner_sha256', ''), ('sylc_sha256', '')]:
                with self.subTest(key=key):
                    manifest.write_text(json.dumps({**doc, key: value}))
                    with self.assertRaises(ValueError):
                        check_w4_models(models, {'a': 'h'}, sylc)

    def test_trace(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            chunks = root / 'chunks.txt'
            events = root / 'events.bin'
            chunks.write_bytes(b'blocks')
            events.write_bytes(b'events')
            with patch.dict(accept.W4_CHUNKS, {True: accept.sha(b'blocks')}), \
                 patch.dict(accept.W4_EVENTS, {True: accept.sha(b'events')}):
                accept.check_w4_trace(root, True)
                for path in [chunks, events]:
                    with self.subTest(name=path.name):
                        original = path.read_bytes()
                        path.write_bytes(original + b'x')
                        with self.assertRaises(ValueError):
                            accept.check_w4_trace(root, True)
                        path.write_bytes(original)


if __name__ == '__main__':
    unittest.main()
