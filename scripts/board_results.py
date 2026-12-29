"""Fixed, offline checks for the two board demonstrations."""

import hashlib
import json
import math
from pathlib import Path
import re
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples/boards/icebreaker"))
from check_serial import check_records

ICE = "icebreaker"
ECP = "ecp5"
RECORDS = 2048
SERIAL = {"baud": 115200, "format": "8N1", "clocks_per_bit": 104}
CLOCK_HZ = 12_000_000
# Pin the reviewed constraints independently of the hash supplied by a bundle.
CONSTRAINTS = {
    ICE: "87132882b9c30e6b7b6fde084c1720213ca910c619303d9c04d5c56228d58e6e",
    ECP: "9719b81de40944660a1db6ed66f0f395529a2edbcb7d89bd13ddf1a86767387f",
}
PROFILES = {
    ICE: {
        "top": "IcebreakerLogger", "board": "iCEBreaker v1.0b",
        "device": "iCE40UP5K", "package": "SG48",
        "constraints": "examples/boards/icebreaker/icebreaker.pcf",
        "image": "logger.bin", "image_kind": "bitstream",
        "reset": "button_n asynchronous low, synchronized release + 131072 stable clocks",
        "uart_capture": "rtl-uart.bin",
    },
    ECP: {
        "top": "Rv32Pins", "board": None,
        "device": "LFE5U-25F", "package": "CABGA381", "speed": 6,
        "constraints": "tests/rv32/ecp5_test.lpf",
        "image": "route.config", "image_kind": "package_only_text_configuration",
        "reset": "rst synchronous high, two rising edges in the pin test",
        "uart_capture": "lowered-uart.bin",
    },
}
ARTIFACTS = {
    ICE: ("board.sv", "board.toml", "netlist.json", "synth.log", "icebreaker.pcf",
          "routed.asc", "route.json", "route.log", "logger.bin", "rtl-uart.bin"),
    ECP: ("soc.sv", "boot_test.json", "firmware.hex", "firmware.elf", "ecp5_test.lpf",
          "lowered.v", "lowered-uart.bin", "mapped.json", "stats.json", "route.json",
          "route.config"),
}
COMMANDS = {
    ICE: ["bash", "scripts/check_icebreaker.sh", "--bitstream"],
    ECP: ["python3", "-B", "tests/rv32/soc_test.py", "--native", "--route", "--artifacts"],
}
COMMON_TOOLS = ("sylc", "python3", "verilator", "make", "g++", "yosys", "iverilog", "vvp")
TOOLS = {
    ICE: (*COMMON_TOOLS, "bash", "nextpnr-ice40", "icepack"),
    ECP: (*COMMON_TOOLS, "clang", "ld.lld", "llvm-objcopy", "nextpnr-ecp5"),
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def regular(path):
    require(path.is_file() and not path.is_symlink(), f"expected a regular file: {path}")
    return path


def digest(path):
    with regular(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_digest(value):
    require(isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value), "invalid SHA-256")


def directory(path, names):
    require(path.is_dir() and not path.is_symlink(), f"expected a directory: {path}")
    diff = set(names) ^ {item.name for item in path.iterdir()}
    require(not diff, f"unexpected or missing entries in {path}: {sorted(diff)}")


def read_json(path):
    def invalid(value):
        raise ValueError(f"invalid JSON number {value} in {path}")

    def unique(pairs):
        result = {}
        for key, value in pairs:
            require(key not in result, f"duplicate {key} in {path}")
            result[key] = value
        return result

    data = json.loads(regular(path).read_text(encoding="utf-8"),
                      object_pairs_hook=unique, parse_constant=invalid)
    require(isinstance(data, dict), f"expected an object in {path}")
    return data


def canonical(value):
    return json.dumps(value, sort_keys=True, indent=2, allow_nan=False) + "\n"


def input_files(target):
    common = ["Cargo.lock", "scripts/board_evidence.py", "scripts/board_results.py",
              "scripts/board_observation.py", "tests/sim/common/sim_harness.hpp",
              "examples/std/uart.syl", PROFILES[target]["constraints"]]
    if target == ICE:
        return common + [
            "scripts/check_icebreaker.sh", "examples/boards/icebreaker/logger.syl",
            "examples/boards/icebreaker/board.toml", "examples/boards/icebreaker/check_serial.py",
            "examples/soc/serial_logger.syl", "tests/sim/icebreaker_test.cpp",
            "tests/sim/icebreaker_power_test.sv", "tests/sim/icebreaker_route_test.py",
            "tests/sim/logger_readback_test.json", "tests/sim/serial_test.py",
        ] + [f"examples/std/{name}.syl" for name in ("stream", "bus", "mem", "cdc", "arbiter", "fifo")]
    return (common + [f"examples/rv32/{name}.syl" for name in (
        "core", "core_decode", "core_execute", "core_fetch", "core_muldiv",
        "soc", "soc_bus", "soc_mmio", "soc_pins",
    )] + [f"examples/rv32/firmware/{name}" for name in (
        "build.py", "demo.c", "memory.ld", "soc.h", "start.S",
    )] + [f"tests/rv32/{name}" for name in (
        "soc_test.py", "soc_test.cpp", "pins_test.sv", "bus_test.cpp",
        "fault_test.c", "exit_test.c", "duplicate_exit_test.c",
    )])


def route_result(target, path):
    report = read_json(path / "route.json")
    clocks = report["fmax"]
    paths = report["critical_paths"]
    require(isinstance(clocks, dict) and len(clocks) == 1 and isinstance(paths, list) and paths,
            "expected one clock and a timing path")
    name, clock = next(iter(clocks.items()))
    estimate = clock["achieved"]
    require("clk" in name and clock["constraint"] == CLOCK_HZ / 1e6
            and math.isfinite(estimate) and estimate >= clock["constraint"],
            f"failed 12 MHz internal timing check: {clock}")
    usage = report["utilization"]
    require(isinstance(usage, dict), "expected utilization by resource")
    resources = {key: item["used"] for key, item in usage.items()}
    require(all(type(n) is int and type(usage[key]["available"]) is int and
                0 <= n <= usage[key]["available"] for key, n in resources.items()), "invalid utilization")
    if target == ICE:
        require(resources["SB_IO"] == 5 and resources["ICESTORM_LC"] > 0, "wrong iCE40 utilization")
        require(".device 5k" in (path / "routed.asc").read_text().splitlines(), "wrong iCE40 device")
        board = tomllib.loads((path / "board.toml").read_text(encoding="utf-8"))
        require(board == {"schema_version": 1, "name": "iCEBreaker", "target": "ice40",
                          "device": "up5k", "package": "sg48", "constraints": "icebreaker.pcf",
                          "clock": "clk", "frequency_mhz": 12}, "wrong iCEBreaker profile")
    else:
        require(resources["TRELLIS_IO"] == 13 and resources["DP16KD"] >= 2,
                "wrong ECP5 utilization")
        config = (path / "route.config").read_text().splitlines()
        require(".device LFE5U-25F" in config and ".comment Part: LFE5U-25F-6CABGA381" in config,
                "wrong ECP5 device or package")
    return {"clock": name, "target_mhz": clock["constraint"], "estimated_mhz": estimate,
            "used": resources}


def simulation_result(target, path):
    log = (path / "flow.log").read_text(encoding="utf-8")
    lines = log.splitlines()
    require(not re.search(r"^\s*(?:SKIP\w*\b|ERROR:|FATAL:)", log, re.MULTILINE | re.IGNORECASE),
            "flow skipped a check or reported an error")
    uart = (path / PROFILES[target]["uart_capture"]).read_bytes()
    if target == ICE:
        checks = ("IcebreakerLogger native startup and readback",
                  f"IcebreakerLogger {RECORDS} records starting at sequence 0",
                  "IcebreakerLogger iCE40 synthesis", "IcebreakerLogger mapped cold start",
                  "IcebreakerLogger route and bitstream round trip")
        check_records([uart], RECORDS, start=0)
        result = {"native": "startup_and_readback", "rtl": "reset_bounce_and_mid_frame_reset",
                  "netlist": "ice40_cold_start", "records": RECORDS, "first_sequence": 0}
    else:
        checks = ("deterministic firmware and linker limits", "Rv32Soc native four-state boot", "Rv32Bus",
                  "Rv32Soc ROM fault", "Rv32Pins ECP5 synthesis",
                  "Rv32Pins gpio=54 passed=1 frames=20 clocks/bit=104")
        require({"tx=1", "gpio=01010100", "halted=1", "exit_valid=1", "exit_code=" + "0" * 32}
                .issubset(lines), "native GPIO, halt or exit signal mismatch")
        require(uart == b"Syl RV32IM 00587354\n", "unexpected lowered RV32 UART output")
        boots = re.findall(r"^PASS Rv32Soc firmware retired=(\d+) uart_stalls=(\d+) active_clocks=(\d+)$",
                           log, re.MULTILINE)
        require(len(boots) == 2 and boots[0] == boots[1] and all(int(n) for n in boots[0]),
                "missing or inconsistent RV32 reset/reboot results")
        require(re.fullmatch(rb"(?:[0-9a-f]{8}\n){1024}", (path / "firmware.hex").read_bytes()),
                "expected a 4096-byte ROM in 1024 little-endian words")
        result = {"native": "four_state_boot", "rtl": "two_boots_and_store_fault",
                  "netlist": "technology_independent", "message": uart.decode("ascii"),
                  "retired": int(boots[0][0]), "uart_stalls": int(boots[0][1]),
                  "active_clocks": int(boots[0][2]), "rtl_clocks_per_bit": 16,
                  "gpio": 84, "exit_code": 0, "terminal_trap": "EBREAK"}
    for marker in checks:
        require(any(line == f"PASS {marker}" or line.startswith((f"PASS {marker} ", f"PASS {marker}:"))
                    for line in lines),
                f"missing evidence for {marker}")
    return result


def run_result(target, path, inputs):
    names = (*ARTIFACTS[target], "flow.log")
    directory(path, names)
    hashes = {name: digest(path / name) for name in names}
    require(all((path / name).stat().st_size for name in names), f"empty artifact under {path}")
    constraint = PROFILES[target]["constraints"]
    require(hashes[Path(constraint).name] == inputs[constraint] == CONSTRAINTS[target],
            "constraints differ from the reviewed pin assignments")
    if target == ICE:
        require(hashes["board.toml"] == inputs["examples/boards/icebreaker/board.toml"],
                "board profile does not match build input")
    return {"files_sha256": hashes, "simulation": simulation_result(target, path),
            "route_estimate": route_result(target, path)}
