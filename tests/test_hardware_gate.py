import importlib.util
import io
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "hardware_gate.py"
SPEC = importlib.util.spec_from_file_location("hardware_gate", SCRIPT)
assert SPEC and SPEC.loader
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class HardwareGateTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        stdout = patch("sys.stdout", io.StringIO())
        stdout.start()
        self.addCleanup(stdout.stop)

    def test_missing_tools_fail_before_build(self):
        with patch.dict(os.environ, PATH=str(self.work)), self.assertRaises(FileNotFoundError):
            gate.preflight(["formal"], self.work)

    def test_unsupported_or_silent_probe_is_not_success(self):
        for code, message in [(0, ""), (0, "no version"), (1, "failed to run v1.0")]:
            result = subprocess.CompletedProcess([], code, message)
            with patch.object(subprocess, "run", return_value=result), self.assertRaises(RuntimeError):
                gate.preflight(["rtl"], self.work)

    def test_rtl_preflight_does_not_require_solvers_or_routing(self):
        result = subprocess.CompletedProcess([], 0, "v1.0")
        with patch.object(subprocess, "run", return_value=result) as run:
            gate.preflight(["rtl"], self.work)
        tools = {call.args[0][0] for call in run.call_args_list}
        self.assertLessEqual({"yosys", "iverilog", "vvp", "verilator"}, tools)
        self.assertTrue(tools.isdisjoint({"sby", "yices-smt2", "nextpnr-ice40", "clang"}))

    def test_logic_requires_all_optional_simulation_and_synthesis_tools(self):
        for missing in ("iverilog", "vvp", "verilator", "yosys"):
            def probe(cmd, missing=missing, **kwargs):
                if cmd[0] == missing:
                    raise FileNotFoundError(missing)
                return subprocess.CompletedProcess(cmd, 0, "v1.0")

            with patch.object(subprocess, "run", side_effect=probe), self.assertRaises(FileNotFoundError):
                gate.preflight(["logic"], self.work)

    def test_protocol_requires_verilator_and_yices_proofs(self):
        def probe(cmd, **kwargs):
            return subprocess.CompletedProcess(cmd, 0, cmd[0] + " v1.0")

        with patch.object(subprocess, "run", side_effect=probe) as run:
            gate.preflight(["protocol"], self.work)
        tools = {call.args[0][0] for call in run.call_args_list}
        self.assertLessEqual({"verilator", "make", "g++", "sby", "yosys", "yosys-smtbmc", "yices-smt2"}, tools)
        self.assertTrue(tools.isdisjoint({"clang", "nextpnr-ice40", "z3"}))

    def test_pinned_versions_reject_shadowed_tools_but_allow_local_alternatives(self):
        banners = {
            "llvm-objcopy": "llvm-objcopy, compatible with GNU objcopy\nLLVM version 22.1.8",
            "yosys": "Yosys 0.69+59 (git sha1 d85872386-dirty, Clang 21.1.8)",
            "verilator": "Verilator 5.053 devel rev v5.052-85-g270c528af",
        }

        def probe(cmd, **kwargs):
            banner = banners.get(cmd[0], gate.CI_VERSIONS.get(cmd[0], "1.0"))
            return subprocess.CompletedProcess(cmd, 0, banner)

        with patch.dict(gate.GROUPS, sample=set(banners)), patch.object(subprocess, "run", side_effect=probe):
            gate.preflight(["sample"], self.work, pinned=True)
            for name, wrong in [("llvm-objcopy", "22.1.80"), ("yosys", "0.69+5"), ("verilator", "5.052")]:
                with patch.dict(banners, {name: wrong}):
                    gate.preflight(["sample"], self.work)
                    with self.assertRaisesRegex(RuntimeError, f"expected {name}"):
                        gate.preflight(["sample"], self.work, pinned=True)

    def test_board_requires_icepack_usage_and_the_actual_simulation_cells(self):
        def probe(cmd, **kwargs):
            if cmd[0] == "icepack":
                return subprocess.CompletedProcess(cmd, 1, "Usage: icepack [options]")
            return subprocess.CompletedProcess(cmd, 0, str(self.work) if cmd[0] == "yosys-config" else "v1.0")

        with patch.object(subprocess, "run", side_effect=probe):
            with self.assertRaisesRegex(RuntimeError, "missing iCE40 simulation cells"):
                gate.preflight(["board"], self.work)
            (self.work / "ice40").mkdir()
            (self.work / "ice40/cells_sim.v").touch()
            gate.preflight(["board"], self.work)

    def test_skip_or_empty_selection_cannot_pass_a_suite(self):
        success = "test result: ok. 1 passed\n"
        for message in ["", "test result: ok. 0 passed", "SKIP simulation\n" + success,
                        "Skipping optional tool\n" + success]:
            result = subprocess.CompletedProcess([], 0, message)
            with patch.object(subprocess, "run", return_value=result), self.assertRaises(RuntimeError):
                gate.cargo_test("cli_test", "board_test::")
